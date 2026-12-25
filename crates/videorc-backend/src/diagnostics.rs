#[cfg(any(not(target_os = "windows"), test))]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use chrono::Utc;

use crate::ffmpeg_work::FfmpegWorkSnapshot;
use crate::frame_store::FrameStoreStats;
use crate::protocol::{
    CameraCapabilityFormat, CaptureRecoveryPhase, CaptureRecoveryStatus, CompositorBackend,
    DiagnosticBottleneck, DiagnosticStats, PermissionPane, PreviewCameraDropReasonStats,
    PreviewCameraStatus, PreviewImagePollCounts, PreviewScreenFrameStatusStats,
    PreviewScreenStatus, PreviewSourceSurfaceBackingStats, PreviewSurfaceBacking, PreviewTransport,
    RecordingTimelineSnapshot, StreamHealth,
};
use crate::source_registry::SourceRegistrySnapshot;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CompositorSourceImportStats {
    pub iosurface_frames: u64,
    pub cvpixelbuffer_frames: u64,
    pub byte_upload_frames: u64,
    pub capture_texture_reuses: u64,
    pub camera_capture_texture_reuses: u64,
    pub screen_capture_texture_reuses: u64,
    pub texture_cache_flushes: u64,
    pub import_failures: u64,
    pub camera_iosurface_frames: u64,
    pub camera_cvpixelbuffer_frames: u64,
    pub camera_byte_upload_frames: u64,
    pub camera_import_failures: u64,
    pub screen_iosurface_frames: u64,
    pub screen_cvpixelbuffer_frames: u64,
    pub screen_byte_upload_frames: u64,
    pub screen_import_failures: u64,
    pub import_time_ms: f64,
}

impl CompositorSourceImportStats {
    pub fn merge(&mut self, other: Self) {
        self.iosurface_frames = self.iosurface_frames.saturating_add(other.iosurface_frames);
        self.cvpixelbuffer_frames = self
            .cvpixelbuffer_frames
            .saturating_add(other.cvpixelbuffer_frames);
        self.byte_upload_frames = self
            .byte_upload_frames
            .saturating_add(other.byte_upload_frames);
        self.capture_texture_reuses = self
            .capture_texture_reuses
            .saturating_add(other.capture_texture_reuses);
        self.camera_capture_texture_reuses = self
            .camera_capture_texture_reuses
            .saturating_add(other.camera_capture_texture_reuses);
        self.screen_capture_texture_reuses = self
            .screen_capture_texture_reuses
            .saturating_add(other.screen_capture_texture_reuses);
        self.texture_cache_flushes = self
            .texture_cache_flushes
            .saturating_add(other.texture_cache_flushes);
        self.import_failures = self.import_failures.saturating_add(other.import_failures);
        self.camera_iosurface_frames = self
            .camera_iosurface_frames
            .saturating_add(other.camera_iosurface_frames);
        self.camera_cvpixelbuffer_frames = self
            .camera_cvpixelbuffer_frames
            .saturating_add(other.camera_cvpixelbuffer_frames);
        self.camera_byte_upload_frames = self
            .camera_byte_upload_frames
            .saturating_add(other.camera_byte_upload_frames);
        self.camera_import_failures = self
            .camera_import_failures
            .saturating_add(other.camera_import_failures);
        self.screen_iosurface_frames = self
            .screen_iosurface_frames
            .saturating_add(other.screen_iosurface_frames);
        self.screen_cvpixelbuffer_frames = self
            .screen_cvpixelbuffer_frames
            .saturating_add(other.screen_cvpixelbuffer_frames);
        self.screen_byte_upload_frames = self
            .screen_byte_upload_frames
            .saturating_add(other.screen_byte_upload_frames);
        self.screen_import_failures = self
            .screen_import_failures
            .saturating_add(other.screen_import_failures);
        self.import_time_ms += other.import_time_ms;
    }
}

/// Process-global request counters for the HTTP image-polling preview transports.
/// A truly OBS-native preview consumes the compositor surface directly and never hits
/// these routes, so a recording session in which these counters climb is — by
/// definition — NOT native (the transport-honesty gate). The "native-surface" label is
/// reserved for the real Metal layer; Electron proof surfaces report their own transport
/// so the badge cannot claim OBS-native parity early. Const-constructible, so it needs no
/// runtime init.
#[derive(Debug)]
pub struct PreviewTransportCounters {
    camera_png: AtomicU64,
    screen_png: AtomicU64,
    production_png: AtomicU64,
    camera_bmp: AtomicU64,
    screen_bmp: AtomicU64,
    live_jpeg: AtomicU64,
    live_mjpeg: AtomicU64,
}

impl PreviewTransportCounters {
    const fn new() -> Self {
        Self {
            camera_png: AtomicU64::new(0),
            screen_png: AtomicU64::new(0),
            production_png: AtomicU64::new(0),
            camera_bmp: AtomicU64::new(0),
            screen_bmp: AtomicU64::new(0),
            live_jpeg: AtomicU64::new(0),
            live_mjpeg: AtomicU64::new(0),
        }
    }

    pub fn record_camera_png(&self) {
        self.camera_png.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_screen_png(&self) {
        self.screen_png.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_production_png(&self) {
        self.production_png.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_camera_bmp(&self) {
        self.camera_bmp.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_screen_bmp(&self) {
        self.screen_bmp.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_live_jpeg(&self) {
        self.live_jpeg.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_live_mjpeg(&self) {
        self.live_mjpeg.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> PreviewImagePollCounts {
        PreviewImagePollCounts {
            camera_png: self.camera_png.load(Ordering::Relaxed),
            screen_png: self.screen_png.load(Ordering::Relaxed),
            production_png: self.production_png.load(Ordering::Relaxed),
            camera_bmp: self.camera_bmp.load(Ordering::Relaxed),
            screen_bmp: self.screen_bmp.load(Ordering::Relaxed),
            live_jpeg: self.live_jpeg.load(Ordering::Relaxed),
            live_mjpeg: self.live_mjpeg.load(Ordering::Relaxed),
        }
    }
}

/// The single process-wide instance, incremented by the preview HTTP handlers and read
/// into every emitted [`DiagnosticStats`] by [`apply_runtime_resource_snapshot`].
pub static PREVIEW_POLL_COUNTS: PreviewTransportCounters = PreviewTransportCounters::new();

/// Which kind of frame a bridge writer tick fed to its encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeInputKind {
    Fresh,
    Repeated,
    Synthetic,
}

/// Bounded sample window for the Media Foundation input-credit wait P95.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const MF_INPUT_CREDIT_WAIT_SAMPLE_LIMIT: usize = 1024;

/// Process-global per-stage frame counters for the ACTIVE capture session,
/// reset at every session start. The record compositor loop, the
/// recording-leg bridge writer thread, and the Media Foundation encoder each
/// bump their own stage; the stop path reads one snapshot into
/// [`DiagnosticStats`] and the `recording-frame-accounting` health event.
/// Relaxed atomics on the hot paths; no lock is taken per frame except the
/// bounded MF wait sample push, which only the Windows writer thread does.
/// Const-constructible, so it needs no runtime init.
#[derive(Debug)]
pub struct RecordingFrameAccounting {
    compositor_ticks: AtomicU64,
    compositor_tick_skipped: AtomicU64,
    bridge_fresh_frames: AtomicU64,
    bridge_repeated_frames: AtomicU64,
    bridge_synthetic_frames: AtomicU64,
    mf_submitted_frames: AtomicU64,
    mf_input_credit_timeouts: AtomicU64,
    mf_input_credit_wait_ms: std::sync::Mutex<Vec<f64>>,
}

/// One scalar read of [`RecordingFrameAccounting`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RecordingFrameAccountingSnapshot {
    pub compositor_ticks: u64,
    pub compositor_tick_skipped: u64,
    pub bridge_fresh_frames: u64,
    pub bridge_repeated_frames: u64,
    pub bridge_synthetic_frames: u64,
    pub mf_submitted_frames: u64,
    pub mf_input_credit_timeouts: u64,
    pub mf_input_credit_wait_p95_ms: Option<f64>,
}

impl RecordingFrameAccounting {
    const fn new() -> Self {
        Self {
            compositor_ticks: AtomicU64::new(0),
            compositor_tick_skipped: AtomicU64::new(0),
            bridge_fresh_frames: AtomicU64::new(0),
            bridge_repeated_frames: AtomicU64::new(0),
            bridge_synthetic_frames: AtomicU64::new(0),
            mf_submitted_frames: AtomicU64::new(0),
            mf_input_credit_timeouts: AtomicU64::new(0),
            mf_input_credit_wait_ms: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Session start: every stage counts from zero for the new session.
    pub fn reset(&self) {
        self.compositor_ticks.store(0, Ordering::Relaxed);
        self.compositor_tick_skipped.store(0, Ordering::Relaxed);
        self.bridge_fresh_frames.store(0, Ordering::Relaxed);
        self.bridge_repeated_frames.store(0, Ordering::Relaxed);
        self.bridge_synthetic_frames.store(0, Ordering::Relaxed);
        self.mf_submitted_frames.store(0, Ordering::Relaxed);
        self.mf_input_credit_timeouts.store(0, Ordering::Relaxed);
        if let Ok(mut samples) = self.mf_input_credit_wait_ms.lock() {
            samples.clear();
        }
    }

    /// One record/stream compositor render tick, plus the whole frame
    /// intervals the loop missed since its previous tick.
    pub fn record_compositor_tick(&self, skipped_intervals: u64) {
        self.compositor_ticks.fetch_add(1, Ordering::Relaxed);
        if skipped_intervals > 0 {
            self.compositor_tick_skipped
                .fetch_add(skipped_intervals, Ordering::Relaxed);
        }
    }

    /// #3116: a frame interval the Windows D3D11 render loop gave up (pool
    /// exhaustion or a full media queue) without composing.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn record_compositor_skipped_interval(&self) {
        self.compositor_tick_skipped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_bridge_input(&self, kind: BridgeInputKind) {
        let counter = match kind {
            BridgeInputKind::Fresh => &self.bridge_fresh_frames,
            BridgeInputKind::Repeated => &self.bridge_repeated_frames,
            BridgeInputKind::Synthetic => &self.bridge_synthetic_frames,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn record_mf_submitted_frame(&self) {
        self.mf_submitted_frames.fetch_add(1, Ordering::Relaxed);
    }

    /// #3116 review: the inputs Media Foundation's `ProcessInput` took, as
    /// one D3D11 encoder progress reports them.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn record_mf_submitted_frames(&self, frames: u64) {
        self.mf_submitted_frames
            .fetch_add(frames, Ordering::Relaxed);
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn record_mf_input_credit_timeout(&self) {
        self.mf_input_credit_timeouts
            .fetch_add(1, Ordering::Relaxed);
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn record_mf_input_credit_wait(&self, waited: Duration) {
        if let Ok(mut samples) = self.mf_input_credit_wait_ms.lock() {
            if samples.len() >= MF_INPUT_CREDIT_WAIT_SAMPLE_LIMIT {
                let overflow = samples.len() + 1 - MF_INPUT_CREDIT_WAIT_SAMPLE_LIMIT;
                samples.drain(0..overflow);
            }
            samples.push(waited.as_secs_f64() * 1000.0);
        }
    }

    pub fn snapshot(&self) -> RecordingFrameAccountingSnapshot {
        let mf_input_credit_wait_p95_ms = self
            .mf_input_credit_wait_ms
            .lock()
            .ok()
            .and_then(|samples| percentile_ms(&samples, 0.95));
        RecordingFrameAccountingSnapshot {
            compositor_ticks: self.compositor_ticks.load(Ordering::Relaxed),
            compositor_tick_skipped: self.compositor_tick_skipped.load(Ordering::Relaxed),
            bridge_fresh_frames: self.bridge_fresh_frames.load(Ordering::Relaxed),
            bridge_repeated_frames: self.bridge_repeated_frames.load(Ordering::Relaxed),
            bridge_synthetic_frames: self.bridge_synthetic_frames.load(Ordering::Relaxed),
            mf_submitted_frames: self.mf_submitted_frames.load(Ordering::Relaxed),
            mf_input_credit_timeouts: self.mf_input_credit_timeouts.load(Ordering::Relaxed),
            mf_input_credit_wait_p95_ms,
        }
    }
}

fn percentile_ms(samples: &[f64], percentile: f64) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((sorted.len() as f64 - 1.0) * percentile).round() as usize;
    sorted.get(rank.min(sorted.len() - 1)).copied()
}

/// The single process-wide instance. Reset by the recording start path and
/// read into every emitted [`DiagnosticStats`] by [`apply_runtime_resource_snapshot`].
pub static RECORDING_FRAME_ACCOUNTING: RecordingFrameAccounting = RecordingFrameAccounting::new();

/// Win11 grind B7: the compositor's live-source serve totals when the
/// current session's diagnostics were reset. Those counters run for the
/// compositor's whole life (the idle Preview included), so a session's own
/// screen holds and camera serves are its final totals minus these.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionSourceServeBaseline {
    pub screen_held_serves: u64,
    pub camera_serves: u64,
    /// W50: a voice take that a screen joined mid-take is no longer still by
    /// design.
    pub screen_fresh_serves: u64,
}

impl SessionSourceServeBaseline {
    pub fn of(stats: &DiagnosticStats) -> Self {
        Self {
            screen_held_serves: stats.compositor_screen_source_held_serves,
            screen_fresh_serves: stats.compositor_screen_source_fresh_serves,
            camera_serves: stats
                .compositor_camera_source_fresh_serves
                .saturating_add(stats.compositor_camera_source_held_serves),
        }
    }
}

static SESSION_SOURCE_SERVE_BASELINE: std::sync::Mutex<SessionSourceServeBaseline> =
    std::sync::Mutex::new(SessionSourceServeBaseline {
        screen_held_serves: 0,
        camera_serves: 0,
        screen_fresh_serves: 0,
    });

/// Recorded by the recording start path when it resets the diagnostics. A
/// new session also starts with no capture fault seen and no screen hold.
pub fn set_session_source_serve_baseline(baseline: SessionSourceServeBaseline) {
    *SESSION_SOURCE_SERVE_BASELINE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = baseline;
    SESSION_CAPTURE_DISTURBED.store(false, std::sync::atomic::Ordering::Release);
    SESSION_LONGEST_SCREEN_HOLD.store(0, std::sync::atomic::Ordering::Release);
    SESSION_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// B7: bumped when a session's diagnostics reset, so a hold streak that
/// began in the idle Preview restarts with the session.
static SESSION_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// B7: the session's longest run of consecutive output ticks that held the
/// screen frame already on air. A Windows capture that silently stops
/// delivering (a locked or sleeping display, a closed window) leaves one
/// long run; a still desktop with Videorc on it leaves short ones, because
/// its timer keeps capture delivering.
static SESSION_LONGEST_SCREEN_HOLD: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub fn session_longest_screen_hold() -> u64 {
    SESSION_LONGEST_SCREEN_HOLD.load(std::sync::atomic::Ordering::Acquire)
}

/// One screen consumer's run of consecutive held ticks (the CPU
/// compositor's screen serves, or the D3D11 pump's ticks), folded into the
/// session's longest hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenHoldStreak {
    epoch: u64,
    run: u64,
}

impl ScreenHoldStreak {
    /// One tick: `held` when it drew the screen frame already on air.
    pub fn observe(&mut self, held: bool) {
        let run = self.advance(
            SESSION_EPOCH.load(std::sync::atomic::Ordering::Acquire),
            held,
        );
        if run > 0 {
            SESSION_LONGEST_SCREEN_HOLD.fetch_max(run, std::sync::atomic::Ordering::AcqRel);
        }
    }

    fn advance(&mut self, epoch: u64, held: bool) -> u64 {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.run = 0;
        }
        self.run = if held { self.run.saturating_add(1) } else { 0 };
        self.run
    }
}

/// B7: what the recording start and stop paths know about the session's
/// screen source, for `recording::still_source_evidence`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionStillSourceWatch {
    pub baseline: SessionSourceServeBaseline,
    pub capture_disturbed: bool,
    pub longest_screen_hold: u64,
}

pub fn session_still_source_watch() -> SessionStillSourceWatch {
    SessionStillSourceWatch {
        baseline: session_source_serve_baseline(),
        capture_disturbed: session_capture_disturbed(),
        longest_screen_hold: session_longest_screen_hold(),
    }
}

/// B7: set when the session's capture stalled or was restarted: capture
/// health named a screen-delivery or compositor-render stage, capture
/// recovery left Idle, a D3D11 media session recovered, or its capture
/// source failed. Sticky until the next session starts, because the final
/// diagnostics hold only the current stage. A disturbed session stores no
/// still-screen evidence, so its identical frames stay freezes.
static SESSION_CAPTURE_DISTURBED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn mark_session_capture_disturbed() {
    SESSION_CAPTURE_DISTURBED.store(true, std::sync::atomic::Ordering::Release);
}

pub fn session_capture_disturbed() -> bool {
    SESSION_CAPTURE_DISTURBED.load(std::sync::atomic::Ordering::Acquire)
}

/// The capture-health stages that mean the screen picture stopped or slowed
/// (B7). `camera-delivery` is left out: a camera in the scene already rules
/// the still-screen evidence out.
fn capture_stage_disturbs_screen(stage: &str) -> bool {
    matches!(stage, "screen-delivery" | "compositor-render")
}

#[cfg(test)]
mod b7_tests {
    use super::{ScreenHoldStreak, capture_stage_disturbs_screen};
    use crate::capture_health::CaptureStage;

    #[test]
    fn b7_a_hold_streak_counts_consecutive_held_ticks_per_session() {
        let mut streak = ScreenHoldStreak::default();
        assert_eq!(streak.advance(1, true), 1);
        assert_eq!(streak.advance(1, true), 2);
        assert_eq!(streak.advance(1, true), 3);
        // A fresh frame ends the run.
        assert_eq!(streak.advance(1, false), 0);
        assert_eq!(streak.advance(1, true), 1);
        assert_eq!(streak.advance(1, true), 2);
        // A new session: a hold that began in the idle Preview restarts.
        assert_eq!(streak.advance(2, true), 1);
    }

    #[test]
    fn b7_screen_and_render_stalls_disturb_the_still_screen_evidence() {
        assert!(capture_stage_disturbs_screen(
            CaptureStage::ScreenDelivery.label()
        ));
        assert!(capture_stage_disturbs_screen(
            CaptureStage::CompositorRender.label()
        ));
        assert!(!capture_stage_disturbs_screen(
            CaptureStage::CameraDelivery.label()
        ));
    }
}

pub fn session_source_serve_baseline() -> SessionSourceServeBaseline {
    *SESSION_SOURCE_SERVE_BASELINE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn apply_recording_frame_accounting(
    mut stats: DiagnosticStats,
    accounting: RecordingFrameAccountingSnapshot,
) -> DiagnosticStats {
    stats.compositor_ticks = accounting.compositor_ticks;
    stats.compositor_tick_skipped = accounting.compositor_tick_skipped;
    stats.encoder_bridge_fresh_frames = accounting.bridge_fresh_frames;
    stats.encoder_bridge_mf_submitted_frames = accounting.mf_submitted_frames;
    stats.encoder_bridge_mf_input_credit_timeouts = accounting.mf_input_credit_timeouts;
    stats.encoder_bridge_mf_input_credit_wait_p95_ms = accounting.mf_input_credit_wait_p95_ms;
    stats
}

/// Session over: the Windows D3D11 media authority for `session_id` no longer
/// exists, so its `live`/`draining` state and fallback reason must not stay
/// pinned to the idle diagnostics until the next session. A snapshot that
/// already belongs to a different session is left untouched.
pub fn apply_windows_d3d11_media_session_end(
    mut stats: DiagnosticStats,
    session_id: &str,
) -> DiagnosticStats {
    if stats.session_id.as_deref() != Some(session_id) {
        return stats;
    }
    stats.windows_d3d11_media.state = crate::protocol::WindowsD3d11MediaState::Unavailable;
    stats.windows_d3d11_media.fallback_reason = None;
    stats.windows_d3d11_media.generation = None;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

fn format_optional_fps(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map_or_else(|| "n/a".to_string(), |value| format!("{value:.1}"))
}

fn format_optional_ms(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map_or_else(|| "n/a".to_string(), |value| format!("{value:.1}ms"))
}

fn format_optional_count(value: Option<u64>) -> String {
    value.map_or_else(|| "n/a".to_string(), |value| value.to_string())
}

fn format_optional_age_ms(value: Option<u64>) -> String {
    value.map_or_else(|| "n/a".to_string(), |value| format!("{value}ms"))
}

fn format_optional_dimensions(width: Option<u32>, height: Option<u32>) -> String {
    match (width, height) {
        (Some(width), Some(height)) => format!("{width}x{height}"),
        _ => "n/a".to_string(),
    }
}

fn estimated_frames(fps: Option<f64>, duration_ms: i64) -> Option<u64> {
    let fps = fps.filter(|fps| fps.is_finite() && *fps > 0.0)?;
    if duration_ms <= 0 {
        return None;
    }
    Some((fps * duration_ms as f64 / 1000.0).round() as u64)
}

/// One-line per-stage frame accounting for the `recording-frame-accounting`
/// health event emitted at session stop. Pure: reads the final
/// [`DiagnosticStats`] snapshot only, so the next support bundle shows WHERE
/// the target cadence was lost (capture -> compositor -> bridge -> encoder).
pub fn format_recording_frame_accounting(stats: &DiagnosticStats, duration_ms: i64) -> String {
    let duration_s = duration_ms.max(0) as f64 / 1000.0;
    let bridge_input = stats
        .encoder_bridge_fresh_frames
        .saturating_add(stats.encoder_bridge_repeated_frames)
        .saturating_add(stats.encoder_bridge_synthetic_frames);
    let legs = FrameAccountingLegs::of(stats);
    let leg = if legs.stream.is_some() {
        " (recording leg)"
    } else {
        ""
    };
    let mut parts = vec![
        format!(
            "duration {duration_s:.1}s @ target {} fps (~{} frames)",
            format_optional_fps(stats.target_fps),
            format_optional_count(estimated_frames(stats.target_fps, duration_ms))
        ),
        format!(
            "captured: screen {} fps (~{}), camera {} fps (~{})",
            format_optional_fps(stats.preview_screen_source_fps),
            format_optional_count(estimated_frames(
                stats.preview_screen_source_fps,
                duration_ms
            )),
            format_optional_fps(stats.preview_camera_source_fps),
            format_optional_count(estimated_frames(
                stats.preview_camera_source_fps,
                duration_ms
            ))
        ),
        format!(
            "compositor: {} ticks, {} intervals skipped, render {} fps, {} dropped, {} cpu, {} cpu-fallback",
            stats.compositor_ticks,
            stats.compositor_tick_skipped,
            format_optional_fps(stats.render_fps),
            stats.preview_dropped_frames,
            stats.compositor_cpu_frames,
            stats.compositor_cpu_fallback_frames
        ),
        format!(
            "source serves: screen {} fresh / {} held (oldest {}ms), camera {} fresh / {} held (oldest {}ms)",
            stats.compositor_screen_source_fresh_serves,
            stats.compositor_screen_source_held_serves,
            stats.compositor_screen_source_served_age_max_ms,
            stats.compositor_camera_source_fresh_serves,
            stats.compositor_camera_source_held_serves,
            stats.compositor_camera_source_served_age_max_ms
        ),
        format!(
            "capture detail: camera {} callbacks / {} didDrop / {} published, PTS gap max {}, native {}, output {}, pixel {}; screen {} callbacks / {} published, callback gap max {}",
            stats.preview_camera_capture_callback_count,
            stats.preview_camera_did_drop_callback_count,
            stats.preview_camera_frame_store_publications,
            format_optional_ms(stats.preview_camera_sample_pts_gap_max_ms),
            format_optional_dimensions(
                stats.preview_camera_selected_format_width,
                stats.preview_camera_selected_format_height
            ),
            format_optional_dimensions(
                stats.preview_camera_actual_width,
                stats.preview_camera_actual_height
            ),
            stats
                .preview_camera_capture_pixel_format
                .as_deref()
                .unwrap_or("n/a"),
            stats.preview_screen_capture_callback_count,
            stats.preview_screen_frame_store_publications,
            format_optional_ms(stats.preview_screen_capture_gap_max_ms)
        ),
        format!(
            "capture attribution: camera late {} / out-of-buffers {} / discontinuity {} / unknown {}; screen complete {} / idle {} / blank {} / suspended {} / started {} / stopped {} / unknown {}",
            stats.preview_camera_drop_reasons.frame_was_late,
            stats.preview_camera_drop_reasons.out_of_buffers,
            stats.preview_camera_drop_reasons.discontinuity,
            stats.preview_camera_drop_reasons.unknown,
            stats.preview_screen_frame_statuses.complete,
            stats.preview_screen_frame_statuses.idle,
            stats.preview_screen_frame_statuses.blank,
            stats.preview_screen_frame_statuses.suspended,
            stats.preview_screen_frame_statuses.started,
            stats.preview_screen_frame_statuses.stopped,
            stats.preview_screen_frame_statuses.unknown
        ),
        format!(
            "Metal sources: {} IOSurface imports / {} CVPixelBuffer imports / {} held reuses (camera {}, screen {}) / {} cache flushes / {} import failures",
            stats.compositor_source_iosurface_import_frames,
            stats.compositor_source_cvpixelbuffer_import_frames,
            stats.compositor_source_capture_texture_reuses,
            stats.compositor_camera_source_capture_texture_reuses,
            stats.compositor_screen_source_capture_texture_reuses,
            stats.compositor_source_texture_cache_flushes,
            stats.compositor_source_import_failures
        ),
        format!(
            "surface backing: camera {} live / {} peak ({} live bytes / {} peak bytes, oldest {}), screen {} live / {} peak ({} live bytes / {} peak bytes, oldest {})",
            stats.preview_camera_surface_backing.live_count,
            stats.preview_camera_surface_backing.peak_count,
            stats.preview_camera_surface_backing.estimated_bytes,
            stats.preview_camera_surface_backing.peak_estimated_bytes,
            format_optional_age_ms(stats.preview_camera_surface_backing.oldest_age_ms),
            stats.preview_screen_surface_backing.live_count,
            stats.preview_screen_surface_backing.peak_count,
            stats.preview_screen_surface_backing.estimated_bytes,
            stats.preview_screen_surface_backing.peak_estimated_bytes,
            format_optional_age_ms(stats.preview_screen_surface_backing.oldest_age_ms)
        ),
        format!(
            "bridge input: {bridge_input} ({} fresh, {} repeat, {} synthetic) at {} fps",
            stats.encoder_bridge_fresh_frames,
            stats.encoder_bridge_repeated_frames,
            stats.encoder_bridge_synthetic_frames,
            format_optional_fps(stats.encoder_bridge_input_fps)
        ),
        format!(
            "submitted{leg}: {} (mf {}), coalesced-dropped {}, encoder-dropped {}",
            legs.recording_submitted,
            stats.encoder_bridge_mf_submitted_frames,
            legs.recording_coalesced_dropped,
            legs.recording_encoder_dropped
        ),
        format!(
            "output pressure: depth {} (high-water {}), oldest {} (high-water {}), last progress {}, pressure {} / recoveries {} / pre-encode skips {} / schedule gaps {}ms, stages encode {} + fifo {}, encoded-AU drops {}",
            stats.encoder_bridge_queue_depth,
            stats.encoder_bridge_output_queue_high_water_frames,
            format_optional_age_ms(stats.encoder_bridge_output_queue_oldest_frame_age_ms),
            format_optional_age_ms(
                stats.encoder_bridge_output_queue_oldest_frame_age_high_water_ms
            ),
            format_optional_age_ms(stats.encoder_bridge_output_last_progress_age_ms),
            stats.encoder_bridge_output_queue_capacity_pressure_events,
            stats.encoder_bridge_output_pressure_recovery_events,
            stats.encoder_bridge_output_pre_encode_skipped_frames,
            stats.encoder_bridge_schedule_skipped_ms,
            stats.encoder_bridge_video_toolbox_pending_encode_frames,
            stats.encoder_bridge_video_toolbox_pending_fifo_frames,
            stats.encoder_bridge_encoded_access_unit_dropped_frames,
        ),
        format!(
            "encoded output{leg}: {} frames ({} bytes, {} errors)",
            legs.recording_encoded_frames,
            legs.recording_encoded_bytes,
            legs.recording_encoded_errors
        ),
    ];
    if let Some(stream) = legs.stream {
        parts.push(stream);
    }
    if let Some(d3d11) = format_windows_d3d11_media_accounting(&stats.windows_d3d11_media) {
        parts.push(d3d11);
    }
    if stats.encoder_bridge_mf_submitted_frames > 0
        || stats.encoder_bridge_mf_input_credit_timeouts > 0
        || stats.encoder_bridge_mf_input_credit_wait_p95_ms.is_some()
    {
        parts.push(format!(
            "mf input credit: wait p95 {}, {} timeouts",
            format_optional_ms(stats.encoder_bridge_mf_input_credit_wait_p95_ms),
            stats.encoder_bridge_mf_input_credit_timeouts
        ));
    }
    format!("Frame accounting: {}.", parts.join("; "))
}

/// #3116 review: the bridge's submitted and encoded counts, per output leg.
/// Bridge input and the Media Foundation count are the recording leg's, so
/// with separate record and stream encoders the line's submitted and encoded
/// totals are the recording leg's too, and the stream leg is named on its
/// own: 600 frames per leg read as 600, not 1,200. The drops and errors
/// beside them are per leg too, so a stream-only drop is never read as the
/// recording's. One encoder (record only, or one shared record+stream
/// encoder) is the one leg.
struct FrameAccountingLegs {
    recording_submitted: u64,
    recording_coalesced_dropped: u64,
    recording_encoder_dropped: u64,
    recording_encoded_frames: u64,
    recording_encoded_bytes: u64,
    recording_encoded_errors: u64,
    stream: Option<String>,
}

impl FrameAccountingLegs {
    fn of(stats: &DiagnosticStats) -> Self {
        if !stats.encoder_bridge_separate_output_encoders_active {
            return Self {
                recording_submitted: stats
                    .encoder_bridge_zero_copy_frames
                    .saturating_add(stats.encoder_bridge_raw_video_copied_frames),
                recording_coalesced_dropped: stats.encoder_bridge_output_queue_dropped_frames,
                recording_encoder_dropped: stats.encoder_bridge_dropped_frames,
                recording_encoded_frames: stats.encoder_bridge_encoded_output_frames,
                recording_encoded_bytes: stats.encoder_bridge_encoded_output_bytes,
                recording_encoded_errors: stats.encoder_bridge_encoded_output_errors,
                stream: None,
            };
        }
        let stream_submitted = stats
            .encoder_bridge_stream_role_diagnostics
            .zero_copy_frames
            .saturating_add(stats.encoder_bridge_stream_raw_video_copied_frames);
        Self {
            recording_submitted: stats
                .encoder_bridge_recording_role_diagnostics
                .zero_copy_frames
                .saturating_add(stats.encoder_bridge_recording_raw_video_copied_frames),
            recording_coalesced_dropped: stats.encoder_bridge_recording_queue_dropped_frames,
            recording_encoder_dropped: stats.encoder_bridge_recording_dropped_frames,
            recording_encoded_frames: stats.encoder_bridge_recording_encoded_output_frames,
            recording_encoded_bytes: stats.encoder_bridge_recording_encoded_output_bytes,
            recording_encoded_errors: stats
                .encoder_bridge_recording_role_diagnostics
                .video_toolbox_probe_errors,
            stream: Some(format!(
                "stream leg: submitted {stream_submitted}, coalesced-dropped {}, encoder-dropped {}, encoded {} frames ({} bytes, {} errors)",
                stats.encoder_bridge_stream_queue_dropped_frames,
                stats.encoder_bridge_stream_dropped_frames,
                stats.encoder_bridge_stream_encoded_output_frames,
                stats.encoder_bridge_stream_encoded_output_bytes,
                stats
                    .encoder_bridge_stream_role_diagnostics
                    .video_toolbox_probe_errors
            )),
        }
    }
}

/// #3116: a take on the Windows D3D11 media path composes, pools and
/// encodes on the GPU, so the CPU compositor's and capture's counts above
/// read zero there. This names the path and where its frames went: composed
/// frames, render-loop ticks given up to pressure, empty NV12 (encoder input)
/// and BGRA pools, how long the encoder held its NV12 textures, and the
/// frames the encoder took on the GPU. `None` when the session never ran on
/// that path.
fn format_windows_d3d11_media_accounting(
    media: &crate::protocol::WindowsD3d11MediaDiagnostics,
) -> Option<String> {
    media.generation?;
    let pressure = media.texture_pool_pressure.as_ref();
    let record_hold = pressure.map(|pressure| &pressure.holds.record);
    Some(format!(
        "D3D11 media: {} composed, {} pressure skips (NV12 pool empty {}, BGRA pool empty {}), record NV12 hold mean {} / max {} over {} releases, {} encoder GPU samples",
        media.texture_import_frames,
        pressure.map_or(0, |pressure| pressure.render_pressure_skips),
        pressure.map_or(0, |pressure| pressure.nv12_exhaustions),
        pressure.map_or(0, |pressure| pressure.bgra_exhaustions),
        format_optional_ms(record_hold.and_then(|hold| hold.mean_ms)),
        format_optional_ms(record_hold.and_then(|hold| hold.max_ms)),
        record_hold.map_or(0, |hold| hold.releases),
        media.encoder_gpu_samples
    ))
}

pub fn idle_diagnostics() -> DiagnosticStats {
    DiagnosticStats {
        session_id: None,
        active_output_mode: None,
        active_scene_revision: None,
        target_fps: None,
        capture_fps: None,
        render_fps: None,
        skipped_frames: 0,
        dropped_frames: 0,
        encoder_speed: None,
        encoder_bridge_queue_depth: 0,
        encoder_bridge_output_queue_high_water_frames: 0,
        encoder_bridge_output_queue_oldest_frame_age_ms: None,
        encoder_bridge_output_queue_oldest_frame_age_high_water_ms: None,
        encoder_bridge_output_last_progress_age_ms: None,
        encoder_bridge_output_queue_capacity_pressure_events: 0,
        encoder_bridge_output_pressure_recovery_events: 0,
        encoder_bridge_output_queue_dropped_frames: 0,
        encoder_bridge_output_pre_encode_skipped_frames: 0,
        encoder_bridge_video_toolbox_pending_encode_frames: 0,
        encoder_bridge_video_toolbox_pending_fifo_frames: 0,
        encoder_bridge_encoded_access_unit_dropped_frames: 0,
        encoder_bridge_recording_output_pressure: Default::default(),
        encoder_bridge_stream_output_pressure: Default::default(),
        encoder_bridge_recording_role_diagnostics: Default::default(),
        encoder_bridge_stream_role_diagnostics: Default::default(),
        encoder_bridge_input_fps: None,
        encoder_bridge_dropped_frames: 0,
        encoder_bridge_recording_dropped_frames: 0,
        encoder_bridge_stream_dropped_frames: 0,
        encoder_bridge_recording_encoder_speed: None,
        encoder_bridge_stream_encoder_speed: None,
        encoder_bridge_repeated_frames: 0,
        encoder_bridge_repeated_frame_bursts: 0,
        encoder_bridge_max_repeated_frame_run: 0,
        encoder_bridge_synthetic_frames: 0,
        encoder_bridge_source_age_ms: None,
        encoder_bridge_source_age_p95_ms: None,
        encoder_bridge_repeated_frame_age_p95_ms: None,
        encoder_bridge_repeated_frame_age_max_ms: None,
        encoder_bridge_metal_target_frames: 0,
        encoder_bridge_raw_video_copied_frames: 0,
        encoder_bridge_recording_raw_video_copied_frames: 0,
        encoder_bridge_stream_raw_video_copied_frames: 0,
        encoder_bridge_metal_target_copied_frames: 0,
        encoder_bridge_metal_target_handle_frames: 0,
        encoder_bridge_zero_copy_frames: 0,
        encoder_bridge_video_toolbox_probe_frames: 0,
        encoder_bridge_video_toolbox_probe_bytes: 0,
        encoder_bridge_video_toolbox_probe_errors: 0,
        encoder_bridge_video_toolbox_output_frames: 0,
        encoder_bridge_video_toolbox_output_bytes: 0,
        encoder_bridge_video_toolbox_output_encode_ms: None,
        encoder_bridge_encoded_output_backend: None,
        encoder_bridge_requested_video_output: None,
        encoder_bridge_effective_video_output: None,
        encoder_bridge_encoded_output_encoder_identity: None,
        encoder_bridge_encoded_output_input_subtype: None,
        encoder_bridge_encoded_output_fallback_reason: None,
        encoder_bridge_encoded_output_frames: 0,
        encoder_bridge_encoded_output_bytes: 0,
        encoder_bridge_encoded_output_errors: 0,
        encoder_bridge_encoded_submit_p95_ms: None,
        encoder_bridge_encoded_fifo_write_p95_ms: None,
        encoder_bridge_active_encoded_output_encoders: 0,
        encoder_bridge_recording_encoded_output_frames: 0,
        encoder_bridge_recording_encoded_output_bytes: 0,
        encoder_bridge_stream_encoded_output_frames: 0,
        encoder_bridge_stream_encoded_output_bytes: 0,
        recording_output_width: None,
        recording_output_height: None,
        recording_output_fps: None,
        recording_output_bitrate_kbps: None,
        stream_output_width: None,
        stream_output_height: None,
        stream_output_fps: None,
        stream_output_bitrate_kbps: None,
        stream_measured_bitrate_kbps: None,
        stream_measured_bitrate_min_kbps: None,
        stream_measured_bitrate_max_kbps: None,
        stream_output_total_bytes: 0,
        recording_measured_bitrate_kbps: None,
        recording_output_total_bytes: 0,
        stream_duplicated_frames: 0,
        stream_delivery: None,
        stream_leg_overflows: None,
        stream_destination_count: None,
        stream_destination_platforms: None,
        microphone_sync_offset_ms: None,
        encoder_bridge_stream_video_toolbox_fifo_write_p95_ms: None,
        encoder_bridge_stream_queue_age_p95_ms: None,
        encoder_bridge_stream_queue_depth_trips: 0,
        encoder_bridge_stream_queue_age_trips: 0,
        encoder_bridge_stream_queue_last_trip: None,
        encoder_bridge_active_video_toolbox_output_encoders: 0,
        encoder_bridge_recording_video_toolbox_output_frames: 0,
        encoder_bridge_recording_video_toolbox_output_bytes: 0,
        encoder_bridge_stream_video_toolbox_output_frames: 0,
        encoder_bridge_stream_video_toolbox_output_bytes: 0,
        encoder_bridge_separate_output_encoders_active: false,
        encoder_bridge_compositor_wait_p95_ms: None,
        encoder_bridge_video_toolbox_submit_p95_ms: None,
        encoder_bridge_raw_video_fifo_write_p95_ms: None,
        encoder_bridge_video_toolbox_fifo_write_p95_ms: None,
        encoder_bridge_video_toolbox_fifo_enqueue_p95_ms: None,
        encoder_bridge_video_toolbox_fifo_enqueue_max_ms: None,
        encoder_bridge_writer_loop_p95_ms: None,
        encoder_bridge_writer_sleep_p95_ms: None,
        encoder_bridge_writer_active_p95_ms: None,
        encoder_bridge_deadline_lag_p95_ms: None,
        encoder_bridge_deadline_lag_max_ms: None,
        encoder_bridge_late_deadline_ticks: 0,
        encoder_bridge_schedule_skipped_ms: 0,
        encoder_bridge_recording_input_fps: None,
        encoder_bridge_stream_input_fps: None,
        encoder_bridge_recording_queue_depth: 0,
        encoder_bridge_recording_queue_oldest_frame_age_ms: None,
        encoder_bridge_recording_queue_capacity_pressure_events: 0,
        encoder_bridge_recording_queue_dropped_frames: 0,
        encoder_bridge_stream_queue_depth: 0,
        encoder_bridge_stream_queue_oldest_frame_age_ms: None,
        encoder_bridge_stream_queue_capacity_pressure_events: 0,
        encoder_bridge_stream_queue_dropped_frames: 0,
        encoder_bridge_recording_writer_loop_p95_ms: None,
        encoder_bridge_stream_writer_loop_p95_ms: None,
        encoder_bridge_recording_writer_active_p95_ms: None,
        encoder_bridge_stream_writer_active_p95_ms: None,
        encoder_bridge_recording_video_toolbox_fifo_enqueue_p95_ms: None,
        encoder_bridge_stream_video_toolbox_fifo_enqueue_p95_ms: None,
        encoder_bridge_recording_video_toolbox_fifo_enqueue_max_ms: None,
        encoder_bridge_stream_video_toolbox_fifo_enqueue_max_ms: None,
        encoder_bridge_error: None,
        encode_backend: None,
        linux_render_nodes: None,
        linux_vaapi_arg_profile: None,
        compositor_backend: None,
        compositor_fallback_reason: None,
        compositor_cpu_frames: 0,
        compositor_cpu_fallback_frames: 0,
        compositor_ticks: 0,
        compositor_tick_skipped: 0,
        encoder_bridge_fresh_frames: 0,
        encoder_bridge_mf_submitted_frames: 0,
        encoder_bridge_mf_input_credit_timeouts: 0,
        encoder_bridge_mf_input_credit_wait_p95_ms: None,
        windows_d3d11_media: Default::default(),
        websocket_transport: Default::default(),
        preview_image_poll_counts: PreviewImagePollCounts::default(),
        preview_target_fps: None,
        preview_frame_age_ms: None,
        preview_transport: PreviewTransport::Unavailable,
        preview_source_fps: Default::default(),
        preview_surface_backing: PreviewSurfaceBacking::None,
        preview_frame_polling_suppressed: false,
        preview_source_pixels_present: false,
        preview_present_fps: None,
        preview_input_to_present_latency_ms: None,
        preview_input_to_present_latency_p50_ms: None,
        preview_input_to_present_latency_p95_ms: None,
        preview_input_to_present_latency_p99_ms: None,
        preview_compositor_frame_lag: None,
        preview_render_frame_time_p50_ms: None,
        preview_render_frame_time_p95_ms: None,
        preview_render_frame_time_p99_ms: None,
        compositor_source_fetch_p95_ms: None,
        compositor_scene_snapshot_p95_ms: None,
        compositor_camera_frame_fetch_p95_ms: None,
        compositor_screen_frame_fetch_p95_ms: None,
        compositor_gpu_prepare_p95_ms: None,
        compositor_gpu_source_texture_p95_ms: None,
        compositor_source_iosurface_import_frames: 0,
        compositor_source_cvpixelbuffer_import_frames: 0,
        compositor_source_byte_upload_frames: 0,
        compositor_source_capture_texture_reuses: 0,
        compositor_camera_source_capture_texture_reuses: 0,
        compositor_screen_source_capture_texture_reuses: 0,
        compositor_source_texture_cache_flushes: 0,
        compositor_metal_cached_capture_source_imports_live_count: None,
        compositor_metal_cached_capture_source_imports_peak_count: None,
        compositor_metal_cached_capture_source_imports_ceiling: None,
        compositor_metal_target_ring_slots_live_count: None,
        compositor_metal_target_ring_slots_peak_count: None,
        compositor_metal_target_ring_slots_ceiling: None,
        encoder_bridge_metal_target_refs_in_flight_live_count: None,
        encoder_bridge_metal_target_refs_in_flight_peak_count: None,
        encoder_bridge_metal_target_refs_in_flight_ceiling: None,
        native_preview_iosurface_import_live_count: None,
        native_preview_iosurface_import_peak_count: None,
        native_preview_iosurface_import_ceiling: None,
        compositor_source_import_failures: 0,
        compositor_camera_source_iosurface_import_frames: 0,
        compositor_camera_source_cvpixelbuffer_import_frames: 0,
        compositor_camera_source_byte_upload_frames: 0,
        compositor_camera_source_import_failures: 0,
        compositor_screen_source_iosurface_import_frames: 0,
        compositor_screen_source_cvpixelbuffer_import_frames: 0,
        compositor_screen_source_byte_upload_frames: 0,
        compositor_screen_source_import_failures: 0,
        compositor_source_import_p95_ms: None,
        compositor_gpu_command_wait_p95_ms: None,
        compositor_gpu_total_p95_ms: None,
        compositor_frame_store_publish_p95_ms: None,
        compositor_tick_gap_p95_ms: None,
        compositor_tick_gap_max_ms: None,
        compositor_live_source_refresh_p95_ms: None,
        compositor_preview_surface_progress_p95_ms: None,
        compositor_status_progress_p95_ms: None,
        compositor_preview_surface_lock_contentions: 0,
        compositor_status_lock_contentions: 0,
        compositor_camera_source_try_lock_misses: 0,
        compositor_screen_source_try_lock_misses: 0,
        compositor_camera_source_blocking_refreshes: 0,
        compositor_screen_source_blocking_refreshes: 0,
        compositor_camera_source_fresh_serves: 0,
        compositor_camera_source_held_serves: 0,
        compositor_camera_source_served_age_max_ms: 0,
        compositor_screen_source_fresh_serves: 0,
        compositor_screen_source_held_serves: 0,
        compositor_screen_source_served_age_max_ms: 0,
        capture_pipeline_degraded_stage: None,
        capture_recovery_phase: None,
        capture_recovery_source: None,
        capture_recovery_attempts: None,
        capture_recovery_last_error: None,
        capture_recovery_last_duration_ms: None,
        preview_repeated_frames: 0,
        preview_late_fps: 0.0,
        preview_surface_resize_count: 0,
        preview_latency_ms: None,
        preview_dropped_frames: 0,
        preview_camera_frame_age_ms: None,
        preview_camera_source_fps: None,
        preview_camera_dropped_frames: 0,
        preview_camera_capture_callback_count: 0,
        preview_camera_did_drop_callback_count: 0,
        preview_camera_frame_store_publications: 0,
        preview_camera_capture_callback_age_ms: None,
        preview_camera_latest_sequence: None,
        preview_camera_capture_pixel_format: None,
        preview_camera_drop_reasons: PreviewCameraDropReasonStats::default(),
        preview_camera_surface_backing: PreviewSourceSurfaceBackingStats::default(),
        preview_camera_state: None,
        preview_camera_device_unique_id: None,
        preview_camera_status_message: None,
        preview_camera_requested_width: None,
        preview_camera_requested_height: None,
        preview_camera_actual_width: None,
        preview_camera_actual_height: None,
        preview_camera_selected_format_width: None,
        preview_camera_selected_format_height: None,
        preview_camera_selected_format_min_fps: None,
        preview_camera_selected_format_max_fps: None,
        preview_camera_capability_device_id: None,
        preview_camera_capability_formats: Vec::new(),
        preview_camera_capability_error: None,
        preview_camera_capture_gap_p95_ms: None,
        preview_camera_capture_gap_p99_ms: None,
        preview_camera_capture_gap_max_ms: None,
        preview_camera_sample_pts_gap_p95_ms: None,
        preview_camera_sample_pts_gap_p99_ms: None,
        preview_camera_sample_pts_gap_max_ms: None,
        preview_camera_pixel_buffer_lock_p95_ms: None,
        preview_camera_row_copy_p95_ms: None,
        preview_camera_publish_p95_ms: None,
        preview_camera_frame_bytes: 0,
        preview_screen_frame_age_ms: None,
        preview_screen_source_fps: None,
        preview_screen_dropped_frames: 0,
        preview_screen_capture_callback_count: 0,
        preview_screen_frame_store_publications: 0,
        preview_screen_capture_callback_age_ms: None,
        preview_screen_latest_sequence: None,
        preview_screen_frame_statuses: PreviewScreenFrameStatusStats::default(),
        preview_screen_surface_backing: PreviewSourceSurfaceBackingStats::default(),
        preview_screen_message: None,
        preview_screen_native_width: None,
        preview_screen_native_height: None,
        preview_screen_requested_width: None,
        preview_screen_requested_height: None,
        preview_screen_actual_width: None,
        preview_screen_actual_height: None,
        preview_screen_iosurface_available: None,
        preview_screen_d3d11_texture_available: None,
        preview_screen_capture_gap_p95_ms: None,
        preview_screen_capture_gap_max_ms: None,
        preview_screen_pixel_buffer_lock_p95_ms: None,
        preview_screen_row_copy_p95_ms: None,
        preview_screen_publish_p95_ms: None,
        preview_screen_frame_bytes: 0,
        preview_screen_capture_queue_depth: 0,
        preview_source_frame_buffer_count: 0,
        preview_source_frame_bytes: 0,
        preview_source_frame_dropped_frames: 0,
        mic_captured_frames: None,
        mic_dropped_frames: 0,
        mic_capture_coverage: None,
        mic_live_level: None,
        mic_live_peak_db: None,
        system_audio_live_level: None,
        system_audio_live_peak_db: None,
        system_audio_captured_frames: None,
        system_audio_active: None,
        audio_mix_clipped_samples: None,
        device_disconnected: false,
        backend_rss_bytes: None,
        active_ffmpeg_processes: 0,
        active_ffprobe_processes: 0,
        ffmpeg_capture_active: false,
        ffmpeg_finalizing_active: false,
        ffmpeg_maintenance_running: false,
        ffmpeg_maintenance_cancel_requested: false,
        ffmpeg_maintenance_deferred_reason: None,
        duplicate_capture_sources: Vec::new(),
        source_registry: SourceRegistrySnapshot::default(),
        bottleneck: DiagnosticBottleneck::None,
        recording_at_risk: false,
        recording_risk_reasons: Vec::new(),
        recording_protected: false,
        recording_startup_barrier_state: None,
        recording_startup_barrier_wait_ms: None,
        recording_startup_barrier_timeout_reason: None,
        first_source_frame_ms: None,
        first_full_resolution_compositor_frame_ms: None,
        first_encoded_frame_ms: None,
        recording_start_timeline: None,
        recording_stop_timeline: None,
        updated_at: Utc::now().to_rfc3339(),
    }
}

pub fn apply_runtime_diagnostics_snapshot(
    stats: DiagnosticStats,
    snapshot: FfmpegWorkSnapshot,
) -> DiagnosticStats {
    apply_metal_retention_snapshot(apply_runtime_resource_snapshot(apply_ffmpeg_work_snapshot(
        stats, snapshot,
    )))
}

fn apply_metal_retention_snapshot(
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] mut stats: DiagnosticStats,
) -> DiagnosticStats {
    #[cfg(target_os = "macos")]
    {
        let retention = crate::metal_compositor::metal_retention_snapshot();
        stats.compositor_metal_cached_capture_source_imports_live_count =
            Some(retention.cached_capture_source_imports_live_count);
        stats.compositor_metal_cached_capture_source_imports_peak_count =
            Some(retention.cached_capture_source_imports_peak_count);
        stats.compositor_metal_cached_capture_source_imports_ceiling =
            Some(retention.cached_capture_source_imports_ceiling);
        stats.compositor_metal_target_ring_slots_live_count =
            Some(retention.target_ring_slots_live_count);
        stats.compositor_metal_target_ring_slots_peak_count =
            Some(retention.target_ring_slots_peak_count);
        stats.compositor_metal_target_ring_slots_ceiling =
            Some(retention.target_ring_slots_ceiling);
        stats.encoder_bridge_metal_target_refs_in_flight_live_count =
            Some(retention.encoder_in_flight_target_refs_live_count);
        stats.encoder_bridge_metal_target_refs_in_flight_peak_count =
            Some(retention.encoder_in_flight_target_refs_peak_count);
        stats.encoder_bridge_metal_target_refs_in_flight_ceiling =
            Some(retention.encoder_in_flight_target_refs_ceiling);
    }
    stats
}

pub fn apply_websocket_transport_stats(
    mut stats: DiagnosticStats,
    websocket_transport: crate::protocol::WebSocketTransportDiagnosticStats,
) -> DiagnosticStats {
    stats.websocket_transport = websocket_transport;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_ffmpeg_work_snapshot(
    mut stats: DiagnosticStats,
    snapshot: FfmpegWorkSnapshot,
) -> DiagnosticStats {
    stats.ffmpeg_capture_active = snapshot.capture_active;
    stats.ffmpeg_finalizing_active = snapshot.finalizing_active;
    stats.ffmpeg_maintenance_running = snapshot.maintenance_running;
    stats.ffmpeg_maintenance_cancel_requested = snapshot.maintenance_cancel_requested;
    stats.ffmpeg_maintenance_deferred_reason = snapshot
        .current_deferral()
        .map(|deferral| deferral.message().to_string());
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_runtime_resource_snapshot(mut stats: DiagnosticStats) -> DiagnosticStats {
    let snapshot = runtime_resource_sampler().snapshot();
    apply_runtime_resource_snapshot_value(&mut stats, snapshot);
    stats.preview_image_poll_counts = PREVIEW_POLL_COUNTS.snapshot();
    let mut stats = apply_recording_frame_accounting(stats, RECORDING_FRAME_ACCOUNTING.snapshot());
    let (at_risk, reasons) = classify_recording_risk(&stats);
    stats.recording_at_risk = at_risk;
    stats.recording_risk_reasons = reasons;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

fn apply_runtime_resource_snapshot_value(
    stats: &mut DiagnosticStats,
    snapshot: RuntimeResourceSnapshot,
) {
    stats.backend_rss_bytes = snapshot.backend_rss_bytes;
    stats.active_ffmpeg_processes = snapshot.active_ffmpeg_processes;
    stats.active_ffprobe_processes = snapshot.active_ffprobe_processes;
}

/// Encoder must keep at least this fraction of real-time speed.
const RISK_ENCODER_SPEED_MIN: f64 = 0.98;
/// Mic capture coverage below this fraction during a run is a capture gap.
const RISK_MIC_COVERAGE_MIN: f64 = 0.95;
/// Video cadence below this fraction of target FPS is user-visible stutter/freeze.
const RISK_VIDEO_FPS_MIN_RATIO: f64 = 0.80;
/// Strict post-recording analysis treats freezes longer than this as quality defects.
const RISK_FRAME_FRESHNESS_BUDGET_MS: f64 = 100.0;
/// Writer work above this p95 budget means encoding/output is blocking frame cadence.
const RISK_WRITER_LOOP_BUDGET_MS: f64 = 100.0;

fn push_ms_budget_risk(
    reasons: &mut Vec<String>,
    label: &str,
    budget_ms: f64,
    metrics: &[(&str, Option<f64>)],
) {
    if !metrics
        .iter()
        .any(|(_, value)| value.is_some_and(|ms| ms > budget_ms))
    {
        return;
    }

    let detail = metrics
        .iter()
        .filter_map(|(name, value)| value.map(|ms| format!("{name} {ms:.0}ms")))
        .collect::<Vec<_>>()
        .join(", ");
    reasons.push(format!("{label} over {budget_ms:.0}ms budget ({detail})"));
}

fn push_video_cadence_risk(
    reasons: &mut Vec<String>,
    label: &str,
    target_fps: Option<f64>,
    actual_fps: Option<f64>,
) {
    let Some(target_fps) = target_fps.filter(|fps| fps.is_finite() && *fps > 0.0) else {
        return;
    };
    let Some(actual_fps) = actual_fps.filter(|fps| fps.is_finite() && *fps >= 0.0) else {
        return;
    };
    let floor = target_fps * RISK_VIDEO_FPS_MIN_RATIO;
    if actual_fps < floor {
        reasons.push(format!(
            "{label} video cadence {actual_fps:.1}fps below {floor:.1}fps floor for {target_fps:.0}fps target"
        ));
    }
}

/// Whether an active recording session is currently being compromised, and why. Pure and
/// deterministic over the diagnostics, so it is unit-tested directly. Returns `(false, [])`
/// when no record/stream session is active — risk is only meaningful during capture.
///
/// Most signals here are cumulative over the run (dropped/duplicate/synthetic frames, mic
/// drops): once a recording HAS taken on a frame defect, it stays "at risk" so the app can
/// never silently present a compromised file as ready. `encoder_speed` and
/// `mic_capture_coverage` are point-in-time and reflect the current state.
pub fn classify_recording_risk(stats: &DiagnosticStats) -> (bool, Vec<String>) {
    let mut reasons = Vec::new();
    let recording = stats.active_output_mode.as_deref().is_some_and(|mode| {
        mode.contains("record") || mode.contains("stream") || mode == "encoder-bridge"
    });
    if !recording {
        return (false, reasons);
    }

    if let Some(speed) = stats.encoder_speed
        && speed < RISK_ENCODER_SPEED_MIN
    {
        reasons.push(format!("encoder behind real-time ({speed:.2}x)"));
    }
    push_video_cadence_risk(
        &mut reasons,
        "capture",
        stats.target_fps,
        stats.capture_fps.or(stats.encoder_bridge_input_fps),
    );
    push_video_cadence_risk(&mut reasons, "render", stats.target_fps, stats.render_fps);
    push_video_cadence_risk(
        &mut reasons,
        "recording output",
        stats
            .recording_output_fps
            .map(f64::from)
            .or(stats.target_fps),
        stats.encoder_bridge_recording_input_fps,
    );
    push_video_cadence_risk(
        &mut reasons,
        "stream output",
        stats.stream_output_fps.map(f64::from).or(stats.target_fps),
        stats.encoder_bridge_stream_input_fps,
    );
    if stats.dropped_frames > 0 {
        reasons.push(format!("encoder dropped {} frame(s)", stats.dropped_frames));
    }
    let recording_queue_dropped_frames = if stats.encoder_bridge_recording_queue_dropped_frames > 0
    {
        stats.encoder_bridge_recording_queue_dropped_frames
    } else if !stats.encoder_bridge_separate_output_encoders_active
        && stats
            .active_output_mode
            .as_deref()
            .is_some_and(|mode| mode.contains("record"))
    {
        stats.encoder_bridge_output_queue_dropped_frames
    } else {
        0
    };
    if recording_queue_dropped_frames > 0 {
        reasons.push(format!(
            "recording output queue dropped {recording_queue_dropped_frames} frame(s) before delivery"
        ));
    }
    if stats.encoder_bridge_repeated_frames > 0 {
        let burst_detail = if stats.encoder_bridge_repeated_frame_bursts > 0
            || stats.encoder_bridge_max_repeated_frame_run > 0
        {
            format!(
                " across {} burst(s), max run {}",
                stats.encoder_bridge_repeated_frame_bursts,
                stats.encoder_bridge_max_repeated_frame_run
            )
        } else {
            String::new()
        };
        reasons.push(format!(
            "{} duplicate frame(s) re-fed to the encoder{burst_detail} (compositor under-run)",
            stats.encoder_bridge_repeated_frames
        ));
    }
    if stats.encoder_bridge_synthetic_frames > 0 {
        reasons.push(format!(
            "{} synthetic filler frame(s) fed (no real source ready)",
            stats.encoder_bridge_synthetic_frames
        ));
    }
    push_ms_budget_risk(
        &mut reasons,
        "encoder source freshness",
        RISK_FRAME_FRESHNESS_BUDGET_MS,
        &[
            ("p95 age", stats.encoder_bridge_source_age_p95_ms),
            (
                "latest age",
                stats
                    .encoder_bridge_source_age_ms
                    .map(|age_ms| age_ms as f64),
            ),
        ],
    );
    push_ms_budget_risk(
        &mut reasons,
        "compositor tick cadence",
        RISK_FRAME_FRESHNESS_BUDGET_MS,
        &[
            ("p95 gap", stats.compositor_tick_gap_p95_ms),
            ("max gap", stats.compositor_tick_gap_max_ms),
        ],
    );
    push_ms_budget_risk(
        &mut reasons,
        "encoder writer deadline",
        RISK_FRAME_FRESHNESS_BUDGET_MS,
        &[
            ("p95 lag", stats.encoder_bridge_deadline_lag_p95_ms),
            ("max lag", stats.encoder_bridge_deadline_lag_max_ms),
        ],
    );
    push_ms_budget_risk(
        &mut reasons,
        "encoder writer loop",
        RISK_WRITER_LOOP_BUDGET_MS,
        &[
            ("p95 total", stats.encoder_bridge_writer_loop_p95_ms),
            ("p95 active", stats.encoder_bridge_writer_active_p95_ms),
            (
                "p95 FIFO enqueue",
                stats.encoder_bridge_video_toolbox_fifo_enqueue_p95_ms,
            ),
            (
                "max FIFO enqueue",
                stats.encoder_bridge_video_toolbox_fifo_enqueue_max_ms,
            ),
        ],
    );
    push_ms_budget_risk(
        &mut reasons,
        "recording encoder writer loop",
        RISK_WRITER_LOOP_BUDGET_MS,
        &[
            (
                "p95 total",
                stats.encoder_bridge_recording_writer_loop_p95_ms,
            ),
            (
                "p95 active",
                stats.encoder_bridge_recording_writer_active_p95_ms,
            ),
            (
                "p95 FIFO enqueue",
                stats.encoder_bridge_recording_video_toolbox_fifo_enqueue_p95_ms,
            ),
            (
                "max FIFO enqueue",
                stats.encoder_bridge_recording_video_toolbox_fifo_enqueue_max_ms,
            ),
        ],
    );
    push_ms_budget_risk(
        &mut reasons,
        "stream encoder writer loop",
        RISK_WRITER_LOOP_BUDGET_MS,
        &[
            ("p95 total", stats.encoder_bridge_stream_writer_loop_p95_ms),
            (
                "p95 active",
                stats.encoder_bridge_stream_writer_active_p95_ms,
            ),
            (
                "p95 FIFO enqueue",
                stats.encoder_bridge_stream_video_toolbox_fifo_enqueue_p95_ms,
            ),
            (
                "max FIFO enqueue",
                stats.encoder_bridge_stream_video_toolbox_fifo_enqueue_max_ms,
            ),
        ],
    );
    if stats.mic_dropped_frames > 0 {
        reasons.push(format!(
            "microphone dropped {} frame(s)",
            stats.mic_dropped_frames
        ));
    }
    if let Some(coverage) = stats.mic_capture_coverage
        && coverage < RISK_MIC_COVERAGE_MIN
    {
        reasons.push(format!(
            "microphone capture gap (coverage {:.0}%)",
            coverage * 100.0
        ));
    }
    if !stats.duplicate_capture_sources.is_empty() {
        reasons.push(format!(
            "duplicate capture of {}",
            stats.duplicate_capture_sources.join(", ")
        ));
    }
    if let Some(reason) = starved_stream_leg_reason(stats) {
        reasons.push(reason);
    }

    (!reasons.is_empty(), reasons)
}

/// Frames the recording leg must have encoded before the second leg is judged
/// (10 s at 30 fps): startup skew between the two bridges is not starvation.
const STREAM_LEG_STARVATION_MIN_FRAMES: u64 = 300;
/// The second encoded leg (the vertical simulcast leg, or a profile-split
/// stream leg) is fed by the same compositor tick as the recording leg, so
/// its frame count tracks the recording's within a handful of frames.
const STREAM_LEG_STARVATION_RATIO: f64 = 0.8;

/// Names a second encoded leg that is falling behind the recording leg.
/// Judged on FRAMES, never bitrate: the 2026-09-21 live session proved the
/// vertical leg can sit at a sixth of its target bitrate on easy content
/// (static screen) while encoding every frame (48,325 vs 48,329).
fn starved_stream_leg_reason(stats: &DiagnosticStats) -> Option<String> {
    if stats.encoder_bridge_active_encoded_output_encoders < 2 {
        return None;
    }
    let recording = stats.encoder_bridge_recording_encoded_output_frames;
    let stream = stats.encoder_bridge_stream_encoded_output_frames;
    if recording < STREAM_LEG_STARVATION_MIN_FRAMES {
        return None;
    }
    if (stream as f64) >= (recording as f64) * STREAM_LEG_STARVATION_RATIO {
        return None;
    }
    Some(format!(
        "second encoded leg{} is starved: {stream} frame(s) encoded against {recording} on the recording leg",
        match (stats.stream_output_width, stats.stream_output_height) {
            (Some(width), Some(height)) => format!(" ({width}x{height})"),
            _ => String::new(),
        }
    ))
}

pub fn apply_duplicate_capture_sources(
    mut stats: DiagnosticStats,
    sources: Vec<String>,
) -> DiagnosticStats {
    stats.duplicate_capture_sources = sources;
    if !stats.duplicate_capture_sources.is_empty()
        && matches!(
            stats.bottleneck,
            DiagnosticBottleneck::None | DiagnosticBottleneck::Unknown
        )
    {
        stats.bottleneck = DiagnosticBottleneck::Capture;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_source_registry_snapshot(
    mut stats: DiagnosticStats,
    snapshot: SourceRegistrySnapshot,
) -> DiagnosticStats {
    stats.source_registry = snapshot;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn starting_diagnostics(
    session_id: &str,
    target_fps: u32,
    active_output_mode: &str,
) -> DiagnosticStats {
    DiagnosticStats {
        session_id: Some(session_id.to_string()),
        active_output_mode: Some(active_output_mode.to_string()),
        target_fps: Some(f64::from(target_fps)),
        bottleneck: DiagnosticBottleneck::Unknown,
        updated_at: Utc::now().to_rfc3339(),
        ..idle_diagnostics()
    }
}

pub fn apply_active_scene_revision(
    mut stats: DiagnosticStats,
    scene_revision: Option<u64>,
) -> DiagnosticStats {
    stats.active_scene_revision = scene_revision;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Which output FFmpeg's progress `bitrate=` / `total_size=` describe: its
/// first output (plan 218 S2). With a recording that is the recording file;
/// without one the first output is an RTMP leg and FFmpeg prints `N/A`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegProgressOutput {
    Stream,
    Recording,
}

#[cfg(test)]
pub fn apply_stream_health(
    stats: DiagnosticStats,
    health: &StreamHealth,
    target_fps: u32,
) -> DiagnosticStats {
    apply_stream_health_from(stats, health, target_fps, FfmpegProgressOutput::Stream)
}

/// Folds the stream's measured video bitrate into the diagnostics, keeping
/// the session's non-zero minimum and maximum.
pub fn apply_measured_stream_bitrate(
    mut stats: DiagnosticStats,
    bitrate_kbps: f64,
) -> DiagnosticStats {
    stats.stream_measured_bitrate_kbps = Some(bitrate_kbps);
    if bitrate_kbps > 0.0 {
        stats.stream_measured_bitrate_min_kbps = Some(
            stats
                .stream_measured_bitrate_min_kbps
                .map_or(bitrate_kbps, |minimum| minimum.min(bitrate_kbps)),
        );
        stats.stream_measured_bitrate_max_kbps = Some(
            stats
                .stream_measured_bitrate_max_kbps
                .map_or(bitrate_kbps, |maximum| maximum.max(bitrate_kbps)),
        );
    }
    stats
}

pub fn apply_stream_health_from(
    mut stats: DiagnosticStats,
    health: &StreamHealth,
    target_fps: u32,
    progress_output: FfmpegProgressOutput,
) -> DiagnosticStats {
    let new_session = stats.session_id.as_deref() != Some(health.session_id.as_str());
    if new_session {
        stats.stream_measured_bitrate_kbps = None;
        stats.stream_measured_bitrate_min_kbps = None;
        stats.stream_measured_bitrate_max_kbps = None;
        stats.stream_output_total_bytes = 0;
        stats.recording_measured_bitrate_kbps = None;
        stats.recording_output_total_bytes = 0;
        stats.stream_duplicated_frames = 0;
    }
    stats.session_id = Some(health.session_id.clone());
    stats.target_fps = Some(f64::from(target_fps));
    // FFmpeg's progress `fps` is delivered-output cadence, not evidence for
    // either the capture or render stage. Those fields remain owned by their
    // stage-specific samplers; aliasing output cadence into both makes
    // attribution report healthy media stages when capture/render are unknown.
    // The bottleneck reads drops since the last sample (#981): the health
    // counter is a session total, and a drop during one reconnect must not
    // name the encoder for the rest of the stream.
    let dropped_frames_since_last_sample = health.dropped_frames.map_or(0, |dropped_frames| {
        let previous = if new_session { 0 } else { stats.dropped_frames };
        dropped_frames.saturating_sub(previous)
    });
    if let Some(dropped_frames) = health.dropped_frames {
        stats.dropped_frames = dropped_frames;
        stats.skipped_frames = dropped_frames;
    }
    let bitrate_kbps = health
        .bitrate_kbps
        .filter(|bitrate_kbps| bitrate_kbps.is_finite() && *bitrate_kbps >= 0.0);
    match progress_output {
        FfmpegProgressOutput::Stream => {
            if let Some(bitrate_kbps) = bitrate_kbps {
                stats = apply_measured_stream_bitrate(stats, bitrate_kbps);
            }
            if let Some(total_bytes) = health.total_bytes {
                stats.stream_output_total_bytes = stats.stream_output_total_bytes.max(total_bytes);
            }
        }
        FfmpegProgressOutput::Recording => {
            if bitrate_kbps.is_some() {
                stats.recording_measured_bitrate_kbps = bitrate_kbps;
            }
            if let Some(total_bytes) = health.total_bytes {
                stats.recording_output_total_bytes =
                    stats.recording_output_total_bytes.max(total_bytes);
            }
        }
    }
    if let Some(duplicated_frames) = health.duplicated_frames {
        stats.stream_duplicated_frames = stats.stream_duplicated_frames.max(duplicated_frames);
    }
    stats.encoder_speed = health
        .speed
        .filter(|speed| speed.is_finite() && *speed >= 0.0);
    stats.bottleneck = classify_bottleneck(
        stats.capture_fps,
        stats.render_fps,
        stats.encoder_speed,
        dropped_frames_since_last_sample,
        stats.mic_dropped_frames,
        target_fps,
        stats.device_disconnected,
    );
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncoderBridgeDiagnosticSnapshot {
    pub queue_depth: u64,
    pub output_queue_high_water_frames: u64,
    pub output_queue_oldest_frame_age_ms: Option<u64>,
    pub output_queue_oldest_frame_age_high_water_ms: Option<u64>,
    pub output_last_progress_age_ms: Option<u64>,
    pub output_queue_capacity_pressure_events: u64,
    pub output_pressure_recovery_events: u64,
    pub output_queue_dropped_frames: u64,
    pub output_pre_encode_skipped_frames: u64,
    pub video_toolbox_pending_encode_frames: u64,
    pub video_toolbox_pending_fifo_frames: u64,
    pub encoded_access_unit_dropped_frames: u64,
    pub recording_output_pressure: crate::protocol::EncoderBridgeRoleOutputPressureStats,
    pub stream_output_pressure: crate::protocol::EncoderBridgeRoleOutputPressureStats,
    pub recording_role_diagnostics: crate::protocol::EncoderBridgeRoleDiagnosticStats,
    pub stream_role_diagnostics: crate::protocol::EncoderBridgeRoleDiagnosticStats,
    pub input_fps: Option<f64>,
    pub dropped_frames: u64,
    pub encoder_speed: Option<f64>,
    pub recording_dropped_frames: u64,
    pub stream_dropped_frames: u64,
    pub recording_encoder_speed: Option<f64>,
    pub stream_encoder_speed: Option<f64>,
    pub repeated_fed_frames: u64,
    pub repeated_frame_bursts: u64,
    pub max_repeated_frame_run: u64,
    pub synthetic_fallback_frames: u64,
    pub source_to_encode_age_ms: Option<u64>,
    pub source_to_encode_age_p95_ms: Option<f64>,
    pub repeated_frame_age_p95_ms: Option<f64>,
    pub repeated_frame_age_max_ms: Option<u64>,
    pub metal_target_frames: u64,
    pub raw_video_copied_frames: u64,
    pub recording_raw_video_copied_frames: u64,
    pub stream_raw_video_copied_frames: u64,
    pub metal_target_copied_frames: u64,
    pub metal_target_handle_frames: u64,
    pub zero_copy_frames: u64,
    pub video_toolbox_probe_frames: u64,
    pub video_toolbox_probe_bytes: u64,
    pub video_toolbox_probe_errors: u64,
    pub video_toolbox_output_frames: u64,
    pub video_toolbox_output_bytes: u64,
    pub video_toolbox_output_encode_ms: Option<u64>,
    pub recording_output_width: Option<u32>,
    pub recording_output_height: Option<u32>,
    pub recording_output_fps: Option<u32>,
    pub recording_output_bitrate_kbps: Option<u32>,
    pub stream_output_width: Option<u32>,
    pub stream_output_height: Option<u32>,
    pub stream_output_fps: Option<u32>,
    pub stream_output_bitrate_kbps: Option<u32>,
    pub active_video_toolbox_output_encoders: u64,
    pub active_encoded_output_encoders: u64,
    pub recording_video_toolbox_output_frames: u64,
    pub recording_video_toolbox_output_bytes: u64,
    pub stream_video_toolbox_output_frames: u64,
    pub stream_video_toolbox_output_bytes: u64,
    pub separate_output_encoders_active: bool,
    pub compositor_wait_p95_ms: Option<f64>,
    pub video_toolbox_submit_p95_ms: Option<f64>,
    pub raw_video_fifo_write_p95_ms: Option<f64>,
    pub video_toolbox_fifo_write_p95_ms: Option<f64>,
    pub video_toolbox_fifo_enqueue_p95_ms: Option<f64>,
    pub video_toolbox_fifo_enqueue_max_ms: Option<f64>,
    pub writer_loop_p95_ms: Option<f64>,
    pub writer_sleep_p95_ms: Option<f64>,
    pub writer_active_p95_ms: Option<f64>,
    pub deadline_lag_p95_ms: Option<f64>,
    pub deadline_lag_max_ms: Option<f64>,
    pub late_deadline_ticks: u64,
    pub schedule_skipped_ms: u64,
    pub recording_input_fps: Option<f64>,
    pub stream_input_fps: Option<f64>,
    pub recording_queue_depth: u64,
    pub recording_queue_oldest_frame_age_ms: Option<u64>,
    pub recording_queue_capacity_pressure_events: u64,
    pub recording_queue_dropped_frames: u64,
    pub stream_queue_depth: u64,
    pub stream_queue_oldest_frame_age_ms: Option<u64>,
    pub stream_queue_capacity_pressure_events: u64,
    pub stream_queue_dropped_frames: u64,
    pub recording_writer_loop_p95_ms: Option<f64>,
    pub stream_writer_loop_p95_ms: Option<f64>,
    pub recording_writer_active_p95_ms: Option<f64>,
    pub stream_writer_active_p95_ms: Option<f64>,
    pub recording_video_toolbox_fifo_enqueue_p95_ms: Option<f64>,
    pub stream_video_toolbox_fifo_enqueue_p95_ms: Option<f64>,
    pub recording_video_toolbox_fifo_enqueue_max_ms: Option<f64>,
    pub stream_video_toolbox_fifo_enqueue_max_ms: Option<f64>,
    /// Plan 218 S2: the stream encoder's own figures. `None`/`0` where this
    /// emission does not come from the writer that feeds the stream, so the
    /// previous stream values are kept.
    pub stream_measured_bitrate_kbps: Option<f64>,
    pub stream_output_total_bytes: Option<u64>,
    pub stream_video_toolbox_fifo_write_p95_ms: Option<f64>,
    pub stream_queue_age_p95_ms: Option<f64>,
    pub stream_queue_depth_trips: Option<u64>,
    pub stream_queue_age_trips: Option<u64>,
    pub stream_queue_last_trip: Option<String>,
    pub stream_delivery: Option<crate::protocol::StreamDeliveryState>,
    pub error: Option<String>,
}

fn finite_non_negative_encoder_stat(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value >= 0.0)
}

pub fn apply_encoder_bridge_stats(
    mut stats: DiagnosticStats,
    bridge: EncoderBridgeDiagnosticSnapshot,
    target_fps: u32,
) -> DiagnosticStats {
    let input_fps = finite_non_negative_encoder_stat(bridge.input_fps);
    let encoder_speed = finite_non_negative_encoder_stat(bridge.encoder_speed);
    let recording_encoder_speed = finite_non_negative_encoder_stat(bridge.recording_encoder_speed);
    let stream_encoder_speed = finite_non_negative_encoder_stat(bridge.stream_encoder_speed);
    let recording_input_fps = finite_non_negative_encoder_stat(bridge.recording_input_fps);
    let stream_input_fps = finite_non_negative_encoder_stat(bridge.stream_input_fps);

    stats.encoder_bridge_queue_depth = bridge.queue_depth;
    stats.encoder_bridge_output_queue_high_water_frames = bridge.output_queue_high_water_frames;
    stats.encoder_bridge_output_queue_oldest_frame_age_ms = bridge.output_queue_oldest_frame_age_ms;
    stats.encoder_bridge_output_queue_oldest_frame_age_high_water_ms =
        bridge.output_queue_oldest_frame_age_high_water_ms;
    stats.encoder_bridge_output_last_progress_age_ms = bridge.output_last_progress_age_ms;
    stats.encoder_bridge_output_queue_capacity_pressure_events =
        bridge.output_queue_capacity_pressure_events;
    stats.encoder_bridge_output_pressure_recovery_events = bridge.output_pressure_recovery_events;
    stats.encoder_bridge_output_queue_dropped_frames = bridge.output_queue_dropped_frames;
    stats.encoder_bridge_output_pre_encode_skipped_frames = bridge.output_pre_encode_skipped_frames;
    stats.encoder_bridge_video_toolbox_pending_encode_frames =
        bridge.video_toolbox_pending_encode_frames;
    stats.encoder_bridge_video_toolbox_pending_fifo_frames =
        bridge.video_toolbox_pending_fifo_frames;
    stats.encoder_bridge_encoded_access_unit_dropped_frames =
        bridge.encoded_access_unit_dropped_frames;
    stats.encoder_bridge_recording_output_pressure = bridge.recording_output_pressure;
    stats.encoder_bridge_stream_output_pressure = bridge.stream_output_pressure;
    stats.encoder_bridge_recording_role_diagnostics = bridge.recording_role_diagnostics;
    stats.encoder_bridge_stream_role_diagnostics = bridge.stream_role_diagnostics;
    stats.encoder_bridge_input_fps = input_fps;
    // Drops since the last bridge sample (#981): the snapshot carries the
    // session total, which must not read as a current encoder problem.
    let dropped_frames_since_last_sample = bridge
        .dropped_frames
        .saturating_sub(stats.encoder_bridge_dropped_frames);
    stats.encoder_bridge_dropped_frames = bridge.dropped_frames;
    stats.encoder_bridge_recording_dropped_frames = bridge.recording_dropped_frames;
    stats.encoder_bridge_stream_dropped_frames = bridge.stream_dropped_frames;
    stats.encoder_bridge_recording_encoder_speed = recording_encoder_speed;
    stats.encoder_bridge_stream_encoder_speed = stream_encoder_speed;
    stats.encoder_bridge_repeated_frames = bridge.repeated_fed_frames;
    stats.encoder_bridge_repeated_frame_bursts = bridge.repeated_frame_bursts;
    stats.encoder_bridge_max_repeated_frame_run = bridge.max_repeated_frame_run;
    stats.encoder_bridge_synthetic_frames = bridge.synthetic_fallback_frames;
    stats.encoder_bridge_source_age_ms = bridge.source_to_encode_age_ms;
    stats.encoder_bridge_source_age_p95_ms = bridge.source_to_encode_age_p95_ms;
    stats.encoder_bridge_repeated_frame_age_p95_ms = bridge.repeated_frame_age_p95_ms;
    stats.encoder_bridge_repeated_frame_age_max_ms = bridge.repeated_frame_age_max_ms;
    stats.encoder_bridge_metal_target_frames = bridge.metal_target_frames;
    stats.encoder_bridge_raw_video_copied_frames = bridge.raw_video_copied_frames;
    stats.encoder_bridge_recording_raw_video_copied_frames =
        bridge.recording_raw_video_copied_frames;
    stats.encoder_bridge_stream_raw_video_copied_frames = bridge.stream_raw_video_copied_frames;
    stats.encoder_bridge_metal_target_copied_frames = bridge.metal_target_copied_frames;
    stats.encoder_bridge_metal_target_handle_frames = bridge.metal_target_handle_frames;
    stats.encoder_bridge_zero_copy_frames = bridge.zero_copy_frames;
    stats.encoder_bridge_video_toolbox_probe_frames = bridge.video_toolbox_probe_frames;
    stats.encoder_bridge_video_toolbox_probe_bytes = bridge.video_toolbox_probe_bytes;
    stats.encoder_bridge_video_toolbox_probe_errors = bridge.video_toolbox_probe_errors;
    stats.encoder_bridge_video_toolbox_output_frames = bridge.video_toolbox_output_frames;
    stats.encoder_bridge_video_toolbox_output_bytes = bridge.video_toolbox_output_bytes;
    stats.encoder_bridge_video_toolbox_output_encode_ms = bridge.video_toolbox_output_encode_ms;
    stats.recording_output_width = bridge.recording_output_width;
    stats.recording_output_height = bridge.recording_output_height;
    stats.recording_output_fps = bridge.recording_output_fps;
    stats.recording_output_bitrate_kbps = bridge.recording_output_bitrate_kbps;
    stats.stream_output_width = bridge.stream_output_width;
    stats.stream_output_height = bridge.stream_output_height;
    stats.stream_output_fps = bridge.stream_output_fps;
    stats.stream_output_bitrate_kbps = bridge.stream_output_bitrate_kbps;
    stats.encoder_bridge_active_video_toolbox_output_encoders =
        bridge.active_video_toolbox_output_encoders;
    stats.encoder_bridge_active_encoded_output_encoders = bridge.active_encoded_output_encoders;
    stats.encoder_bridge_encoded_output_frames = bridge.video_toolbox_output_frames;
    stats.encoder_bridge_encoded_output_bytes = bridge.video_toolbox_output_bytes;
    stats.encoder_bridge_encoded_output_errors = bridge.video_toolbox_probe_errors;
    stats.encoder_bridge_encoded_submit_p95_ms = bridge.video_toolbox_submit_p95_ms;
    stats.encoder_bridge_encoded_fifo_write_p95_ms = bridge.video_toolbox_fifo_write_p95_ms;
    stats.encoder_bridge_recording_encoded_output_frames =
        bridge.recording_video_toolbox_output_frames;
    stats.encoder_bridge_recording_encoded_output_bytes =
        bridge.recording_video_toolbox_output_bytes;
    stats.encoder_bridge_stream_encoded_output_frames = bridge.stream_video_toolbox_output_frames;
    stats.encoder_bridge_stream_encoded_output_bytes = bridge.stream_video_toolbox_output_bytes;
    stats.encoder_bridge_recording_video_toolbox_output_frames =
        bridge.recording_video_toolbox_output_frames;
    stats.encoder_bridge_recording_video_toolbox_output_bytes =
        bridge.recording_video_toolbox_output_bytes;
    stats.encoder_bridge_stream_video_toolbox_output_frames =
        bridge.stream_video_toolbox_output_frames;
    stats.encoder_bridge_stream_video_toolbox_output_bytes =
        bridge.stream_video_toolbox_output_bytes;
    stats.encoder_bridge_separate_output_encoders_active = bridge.separate_output_encoders_active;
    stats.encoder_bridge_compositor_wait_p95_ms = bridge.compositor_wait_p95_ms;
    stats.encoder_bridge_video_toolbox_submit_p95_ms = bridge.video_toolbox_submit_p95_ms;
    stats.encoder_bridge_raw_video_fifo_write_p95_ms = bridge.raw_video_fifo_write_p95_ms;
    stats.encoder_bridge_video_toolbox_fifo_write_p95_ms = bridge.video_toolbox_fifo_write_p95_ms;
    stats.encoder_bridge_video_toolbox_fifo_enqueue_p95_ms =
        bridge.video_toolbox_fifo_enqueue_p95_ms;
    stats.encoder_bridge_video_toolbox_fifo_enqueue_max_ms =
        bridge.video_toolbox_fifo_enqueue_max_ms;
    stats.encoder_bridge_writer_loop_p95_ms = bridge.writer_loop_p95_ms;
    stats.encoder_bridge_writer_sleep_p95_ms = bridge.writer_sleep_p95_ms;
    stats.encoder_bridge_writer_active_p95_ms = bridge.writer_active_p95_ms;
    stats.encoder_bridge_deadline_lag_p95_ms = bridge.deadline_lag_p95_ms;
    stats.encoder_bridge_deadline_lag_max_ms = bridge.deadline_lag_max_ms;
    stats.encoder_bridge_late_deadline_ticks = bridge.late_deadline_ticks;
    stats.encoder_bridge_schedule_skipped_ms = bridge.schedule_skipped_ms;
    stats.encoder_bridge_recording_input_fps = recording_input_fps;
    stats.encoder_bridge_stream_input_fps = stream_input_fps;
    // Plan 218 S2: the stream's bitrate is what its encoder produced. A
    // recording-role emission in a split session carries none and keeps the
    // stream writer's last figures.
    if let Some(bitrate_kbps) =
        finite_non_negative_encoder_stat(bridge.stream_measured_bitrate_kbps)
    {
        stats = apply_measured_stream_bitrate(stats, bitrate_kbps);
    }
    if let Some(total_bytes) = bridge.stream_output_total_bytes {
        stats.stream_output_total_bytes = stats.stream_output_total_bytes.max(total_bytes);
    }
    if bridge.stream_video_toolbox_fifo_write_p95_ms.is_some() {
        stats.encoder_bridge_stream_video_toolbox_fifo_write_p95_ms =
            bridge.stream_video_toolbox_fifo_write_p95_ms;
    }
    if bridge.stream_queue_age_p95_ms.is_some() {
        stats.encoder_bridge_stream_queue_age_p95_ms = bridge.stream_queue_age_p95_ms;
    }
    if let Some(trips) = bridge.stream_queue_depth_trips {
        stats.encoder_bridge_stream_queue_depth_trips = trips;
    }
    if let Some(trips) = bridge.stream_queue_age_trips {
        stats.encoder_bridge_stream_queue_age_trips = trips;
    }
    if bridge.stream_queue_last_trip.is_some() {
        stats.encoder_bridge_stream_queue_last_trip = bridge.stream_queue_last_trip;
    }
    if bridge.stream_delivery.is_some() {
        stats.stream_delivery = bridge.stream_delivery;
    }
    stats.encoder_bridge_recording_queue_depth = bridge.recording_queue_depth;
    stats.encoder_bridge_recording_queue_oldest_frame_age_ms =
        bridge.recording_queue_oldest_frame_age_ms;
    stats.encoder_bridge_recording_queue_capacity_pressure_events =
        bridge.recording_queue_capacity_pressure_events;
    stats.encoder_bridge_recording_queue_dropped_frames = bridge.recording_queue_dropped_frames;
    stats.encoder_bridge_stream_queue_depth = bridge.stream_queue_depth;
    stats.encoder_bridge_stream_queue_oldest_frame_age_ms = bridge.stream_queue_oldest_frame_age_ms;
    stats.encoder_bridge_stream_queue_capacity_pressure_events =
        bridge.stream_queue_capacity_pressure_events;
    stats.encoder_bridge_stream_queue_dropped_frames = bridge.stream_queue_dropped_frames;
    stats.encoder_bridge_recording_writer_loop_p95_ms = bridge.recording_writer_loop_p95_ms;
    stats.encoder_bridge_stream_writer_loop_p95_ms = bridge.stream_writer_loop_p95_ms;
    stats.encoder_bridge_recording_writer_active_p95_ms = bridge.recording_writer_active_p95_ms;
    stats.encoder_bridge_stream_writer_active_p95_ms = bridge.stream_writer_active_p95_ms;
    stats.encoder_bridge_recording_video_toolbox_fifo_enqueue_p95_ms =
        bridge.recording_video_toolbox_fifo_enqueue_p95_ms;
    stats.encoder_bridge_stream_video_toolbox_fifo_enqueue_p95_ms =
        bridge.stream_video_toolbox_fifo_enqueue_p95_ms;
    stats.encoder_bridge_recording_video_toolbox_fifo_enqueue_max_ms =
        bridge.recording_video_toolbox_fifo_enqueue_max_ms;
    stats.encoder_bridge_stream_video_toolbox_fifo_enqueue_max_ms =
        bridge.stream_video_toolbox_fifo_enqueue_max_ms;
    stats.encoder_bridge_error = bridge.error;
    stats.capture_fps = stats.encoder_bridge_input_fps;
    stats.dropped_frames = bridge.dropped_frames;
    stats.skipped_frames = bridge.dropped_frames;
    stats.encoder_speed = finite_non_negative_encoder_stat(stats.encoder_speed);
    if bridge.encoder_speed.is_some() {
        stats.encoder_speed = encoder_speed;
    }
    stats.bottleneck = classify_bottleneck(
        stats.capture_fps,
        stats.render_fps,
        stats.encoder_speed,
        dropped_frames_since_last_sample,
        stats.mic_dropped_frames,
        target_fps,
        stats.device_disconnected,
    );
    if stats.encoder_bridge_error.is_some() {
        stats.bottleneck = DiagnosticBottleneck::Encoder;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingStartupBarrierDiagnosticSnapshot {
    pub state: String,
    pub wait_ms: u64,
    pub timeout_reason: Option<String>,
    pub first_source_frame_ms: Option<u64>,
    pub first_full_resolution_compositor_frame_ms: Option<u64>,
    pub first_encoded_frame_ms: Option<u64>,
}

pub fn apply_recording_startup_barrier_stats(
    mut stats: DiagnosticStats,
    barrier: RecordingStartupBarrierDiagnosticSnapshot,
) -> DiagnosticStats {
    stats.recording_startup_barrier_state = Some(barrier.state);
    stats.recording_startup_barrier_wait_ms = Some(barrier.wait_ms);
    stats.recording_startup_barrier_timeout_reason = barrier.timeout_reason;
    stats.first_source_frame_ms = barrier.first_source_frame_ms;
    stats.first_full_resolution_compositor_frame_ms =
        barrier.first_full_resolution_compositor_frame_ms;
    stats.first_encoded_frame_ms = barrier.first_encoded_frame_ms;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Folds a start/stop latency timeline into the diagnostics snapshot. Routed
/// by `snapshot.kind`; unknown kinds are ignored so telemetry can never fail.
pub fn apply_recording_timeline_stats(
    mut stats: DiagnosticStats,
    snapshot: RecordingTimelineSnapshot,
) -> DiagnosticStats {
    match snapshot.kind.as_str() {
        "start" => stats.recording_start_timeline = Some(snapshot),
        "stop" => stats.recording_stop_timeline = Some(snapshot),
        _ => return stats,
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_camera_source_stats(
    mut stats: DiagnosticStats,
    status: &PreviewCameraStatus,
) -> DiagnosticStats {
    stats.preview_camera_frame_age_ms = status.frame_age_ms;
    stats.preview_camera_source_fps = status.source_fps;
    // Drops name the capture stage only while they grow (#981): the status
    // carries a run total, and one old drop is not a current slowdown.
    let dropped_frames_since_last_sample = status
        .dropped_frames
        .saturating_sub(stats.preview_camera_dropped_frames);
    stats.preview_camera_dropped_frames = status.dropped_frames;
    stats.preview_camera_state = Some(status.state.clone());
    stats.preview_camera_device_unique_id = status.device_unique_id.clone();
    stats.preview_camera_status_message = status.message.clone();
    stats.preview_camera_requested_width = status.requested_width;
    stats.preview_camera_requested_height = status.requested_height;
    stats.preview_camera_actual_width = status.actual_width;
    stats.preview_camera_actual_height = status.actual_height;
    stats.preview_camera_selected_format_width = status.selected_format_width;
    stats.preview_camera_selected_format_height = status.selected_format_height;
    stats.preview_camera_selected_format_min_fps = status.selected_format_min_fps;
    stats.preview_camera_selected_format_max_fps = status.selected_format_max_fps;
    if dropped_frames_since_last_sample > 0 {
        stats.bottleneck = DiagnosticBottleneck::Capture;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewCameraCaptureStats {
    pub callback_count: u64,
    pub did_drop_callback_count: u64,
    pub frame_store_publications: u64,
    pub callback_age_ms: Option<u64>,
    pub latest_sequence: Option<u64>,
    pub pixel_format: Option<String>,
    pub drop_reasons: PreviewCameraDropReasonStats,
}

pub fn apply_preview_camera_capture_stats(
    mut stats: DiagnosticStats,
    capture: PreviewCameraCaptureStats,
) -> DiagnosticStats {
    stats.preview_camera_capture_callback_count = capture.callback_count;
    stats.preview_camera_did_drop_callback_count = capture.did_drop_callback_count;
    stats.preview_camera_frame_store_publications = capture.frame_store_publications;
    stats.preview_camera_capture_callback_age_ms = capture.callback_age_ms;
    stats.preview_camera_latest_sequence = capture.latest_sequence;
    stats.preview_camera_capture_pixel_format = capture.pixel_format;
    stats.preview_camera_drop_reasons = capture.drop_reasons;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_camera_capability_stats(
    mut stats: DiagnosticStats,
    camera_id: Option<String>,
    formats: Vec<CameraCapabilityFormat>,
    error: Option<String>,
) -> DiagnosticStats {
    stats.preview_camera_capability_device_id = camera_id;
    stats.preview_camera_capability_formats = formats;
    stats.preview_camera_capability_error = error;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PreviewCameraCaptureTimingStats {
    pub capture_gap_p95_ms: Option<f64>,
    pub capture_gap_p99_ms: Option<f64>,
    pub capture_gap_max_ms: Option<f64>,
    pub sample_pts_gap_p95_ms: Option<f64>,
    pub sample_pts_gap_p99_ms: Option<f64>,
    pub sample_pts_gap_max_ms: Option<f64>,
    pub pixel_buffer_lock_p95_ms: Option<f64>,
    pub row_copy_p95_ms: Option<f64>,
    pub publish_p95_ms: Option<f64>,
    pub frame_bytes: u64,
}

pub fn apply_preview_camera_capture_timing_stats(
    mut stats: DiagnosticStats,
    timings: PreviewCameraCaptureTimingStats,
) -> DiagnosticStats {
    stats.preview_camera_capture_gap_p95_ms = timings.capture_gap_p95_ms;
    stats.preview_camera_capture_gap_p99_ms = timings.capture_gap_p99_ms;
    stats.preview_camera_capture_gap_max_ms = timings.capture_gap_max_ms;
    stats.preview_camera_sample_pts_gap_p95_ms = timings.sample_pts_gap_p95_ms;
    stats.preview_camera_sample_pts_gap_p99_ms = timings.sample_pts_gap_p99_ms;
    stats.preview_camera_sample_pts_gap_max_ms = timings.sample_pts_gap_max_ms;
    stats.preview_camera_pixel_buffer_lock_p95_ms = timings.pixel_buffer_lock_p95_ms;
    stats.preview_camera_row_copy_p95_ms = timings.row_copy_p95_ms;
    stats.preview_camera_publish_p95_ms = timings.publish_p95_ms;
    stats.preview_camera_frame_bytes = timings.frame_bytes;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_screen_source_stats(
    mut stats: DiagnosticStats,
    status: &PreviewScreenStatus,
) -> DiagnosticStats {
    stats.preview_screen_frame_age_ms = status.frame_age_ms;
    stats.preview_screen_source_fps = status.source_fps;
    // Same rule as the camera (#981): only new drops name the capture stage.
    // A static screen's idle callbacks are not drops (preview_screen.rs).
    let dropped_frames_since_last_sample = status
        .dropped_frames
        .saturating_sub(stats.preview_screen_dropped_frames);
    stats.preview_screen_dropped_frames = status.dropped_frames;
    stats.preview_screen_message = status.message.clone();
    stats.preview_screen_native_width = status.native_width;
    stats.preview_screen_native_height = status.native_height;
    stats.preview_screen_requested_width = status.requested_width;
    stats.preview_screen_requested_height = status.requested_height;
    stats.preview_screen_actual_width = status.actual_width;
    stats.preview_screen_actual_height = status.actual_height;
    stats.preview_screen_iosurface_available = status.iosurface_available;
    stats.preview_screen_d3d11_texture_available = status.d3d11_texture_available;
    if dropped_frames_since_last_sample > 0 {
        stats.bottleneck = DiagnosticBottleneck::Capture;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreviewScreenCaptureStats {
    pub callback_count: u64,
    pub frame_store_publications: u64,
    pub callback_age_ms: Option<u64>,
    pub latest_sequence: Option<u64>,
    pub frame_statuses: PreviewScreenFrameStatusStats,
}

pub fn apply_preview_screen_capture_stats(
    mut stats: DiagnosticStats,
    capture: PreviewScreenCaptureStats,
) -> DiagnosticStats {
    stats.preview_screen_capture_callback_count = capture.callback_count;
    stats.preview_screen_frame_store_publications = capture.frame_store_publications;
    stats.preview_screen_capture_callback_age_ms = capture.callback_age_ms;
    stats.preview_screen_latest_sequence = capture.latest_sequence;
    stats.preview_screen_frame_statuses = capture.frame_statuses;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PreviewScreenCaptureTimingStats {
    pub capture_gap_p95_ms: Option<f64>,
    pub capture_gap_max_ms: Option<f64>,
    pub pixel_buffer_lock_p95_ms: Option<f64>,
    pub row_copy_p95_ms: Option<f64>,
    pub publish_p95_ms: Option<f64>,
    pub frame_bytes: u64,
    pub capture_queue_depth: u32,
}

pub fn apply_preview_screen_capture_timing_stats(
    mut stats: DiagnosticStats,
    timings: PreviewScreenCaptureTimingStats,
) -> DiagnosticStats {
    stats.preview_screen_capture_gap_p95_ms = timings.capture_gap_p95_ms;
    stats.preview_screen_capture_gap_max_ms = timings.capture_gap_max_ms;
    stats.preview_screen_pixel_buffer_lock_p95_ms = timings.pixel_buffer_lock_p95_ms;
    stats.preview_screen_row_copy_p95_ms = timings.row_copy_p95_ms;
    stats.preview_screen_publish_p95_ms = timings.publish_p95_ms;
    stats.preview_screen_frame_bytes = timings.frame_bytes;
    stats.preview_screen_capture_queue_depth = timings.capture_queue_depth;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_source_frame_store_stats(
    mut stats: DiagnosticStats,
    camera: FrameStoreStats,
    screen: FrameStoreStats,
) -> DiagnosticStats {
    stats.preview_camera_surface_backing = surface_backing_stats(camera);
    stats.preview_screen_surface_backing = surface_backing_stats(screen);
    stats.preview_source_frame_buffer_count =
        camera.buffer_count.saturating_add(screen.buffer_count);
    stats.preview_source_frame_bytes = camera.bytes_retained.saturating_add(screen.bytes_retained);
    stats.preview_source_frame_dropped_frames =
        camera.frames_dropped.saturating_add(screen.frames_dropped);
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

fn surface_backing_stats(stats: FrameStoreStats) -> PreviewSourceSurfaceBackingStats {
    PreviewSourceSurfaceBackingStats {
        live_count: stats.surface_backing_live_count,
        peak_count: stats.surface_backing_peak_count,
        estimated_bytes: stats.surface_backing_estimated_bytes,
        peak_estimated_bytes: stats.surface_backing_peak_estimated_bytes,
        oldest_age_ms: stats.surface_backing_oldest_age_ms,
    }
}

pub fn apply_preview_stats(
    mut stats: DiagnosticStats,
    preview_latency_ms: Option<u64>,
    preview_dropped_frames: u64,
    preview_target_fps: Option<f64>,
    preview_transport: PreviewTransport,
) -> DiagnosticStats {
    stats.preview_latency_ms = preview_latency_ms;
    stats.preview_dropped_frames = preview_dropped_frames;
    stats.preview_target_fps = preview_target_fps;
    stats.preview_transport = preview_transport;
    if let Some(preview_latency_ms) = preview_latency_ms {
        let fps = 1000.0 / preview_latency_ms.max(1) as f64;
        stats
            .preview_source_fps
            .insert("fallback-composite".to_string(), fps);
        stats.preview_input_to_present_latency_p50_ms = Some(preview_latency_ms);
        stats.preview_input_to_present_latency_p95_ms = Some(preview_latency_ms);
        stats.preview_input_to_present_latency_p99_ms = Some(preview_latency_ms);
        stats.preview_render_frame_time_p50_ms = Some(preview_latency_ms as f64);
        stats.preview_render_frame_time_p95_ms = Some(preview_latency_ms as f64);
        stats.preview_render_frame_time_p99_ms = Some(preview_latency_ms as f64);
    }
    if preview_dropped_frames > 0 {
        stats.bottleneck = DiagnosticBottleneck::Preview;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_frame_age(
    mut stats: DiagnosticStats,
    preview_frame_age_ms: u64,
    preview_present_fps: Option<f64>,
    preview_repeated_frames: u64,
) -> DiagnosticStats {
    stats.preview_frame_age_ms = Some(preview_frame_age_ms);
    stats.preview_input_to_present_latency_ms = Some(preview_frame_age_ms);
    stats.preview_input_to_present_latency_p50_ms = Some(preview_frame_age_ms);
    stats.preview_input_to_present_latency_p95_ms = Some(preview_frame_age_ms);
    stats.preview_input_to_present_latency_p99_ms = Some(preview_frame_age_ms);
    stats.preview_present_fps = preview_present_fps;
    stats.preview_repeated_frames = preview_repeated_frames;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_preview_surface_resize(
    mut stats: DiagnosticStats,
    resize_count: u64,
) -> DiagnosticStats {
    stats.preview_surface_resize_count = resize_count;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Cumulative CPU-rendered frames of one compositor run, split by meaning:
/// `cpu` is an expected CPU path (platforms or scenes without a GPU compositor)
/// and never a fault; `fallback` means a GPU compositor was expected and not
/// reached. Windows used to count every frame as `fallback`, so a healthy
/// session read as degraded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompositorCpuFrameCounts {
    pub cpu: u64,
    pub fallback: u64,
}

impl CompositorCpuFrameCounts {
    /// Attribute one published frame to its CPU bucket (GPU frames count nowhere).
    pub fn record(&mut self, backend: CompositorBackend) {
        match backend {
            CompositorBackend::Cpu => self.cpu = self.cpu.saturating_add(1),
            CompositorBackend::CpuFallback => self.fallback = self.fallback.saturating_add(1),
            CompositorBackend::Metal | CompositorBackend::D3d11 | CompositorBackend::Gles => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn apply_compositor_stats(
    mut stats: DiagnosticStats,
    target_fps: u32,
    preview_transport: PreviewTransport,
    preview_surface_backing: PreviewSurfaceBacking,
    compositor_backend: CompositorBackend,
    compositor_fallback_reason: Option<String>,
    compositor_cpu_frame_counts: CompositorCpuFrameCounts,
    render_fps: f64,
    frame_age_ms: u64,
    repeated_frames: u64,
    late_fps: f64,
    new_dropped_frames: u64,
    render_frame_time_p50_ms: f64,
    render_frame_time_p95_ms: f64,
    render_frame_time_p99_ms: f64,
) -> DiagnosticStats {
    let preview_presenting = preview_transport.is_surface();
    stats.preview_target_fps = preview_presenting.then_some(f64::from(target_fps));
    stats.preview_frame_age_ms = preview_presenting.then_some(frame_age_ms);
    stats.preview_transport = preview_transport;
    stats.preview_surface_backing = preview_surface_backing;
    if !preview_presenting {
        stats.preview_frame_polling_suppressed = false;
        stats.preview_source_pixels_present = false;
    }
    stats.compositor_backend = Some(compositor_backend);
    stats.compositor_fallback_reason = compositor_fallback_reason;
    stats.compositor_cpu_frames = compositor_cpu_frame_counts.cpu;
    stats.compositor_cpu_fallback_frames = compositor_cpu_frame_counts.fallback;
    stats
        .preview_source_fps
        .insert("synthetic-compositor".to_string(), render_fps);
    stats.render_fps = Some(render_fps);
    stats.preview_present_fps = preview_presenting.then_some(render_fps);
    stats.preview_input_to_present_latency_ms = preview_presenting.then_some(frame_age_ms);
    stats.preview_input_to_present_latency_p50_ms = preview_presenting.then_some(frame_age_ms);
    stats.preview_input_to_present_latency_p95_ms = preview_presenting.then_some(frame_age_ms);
    stats.preview_input_to_present_latency_p99_ms = preview_presenting.then_some(frame_age_ms);
    stats.preview_render_frame_time_p50_ms = preview_presenting.then_some(render_frame_time_p50_ms);
    stats.preview_render_frame_time_p95_ms = preview_presenting.then_some(render_frame_time_p95_ms);
    stats.preview_render_frame_time_p99_ms = preview_presenting.then_some(render_frame_time_p99_ms);
    stats.preview_repeated_frames = if preview_presenting {
        repeated_frames
    } else {
        0
    };
    stats.preview_late_fps = if preview_presenting { late_fps } else { 0.0 };
    stats.preview_latency_ms = preview_presenting.then_some(frame_age_ms);
    // The presenter adds its own drops to the same count, so both only ever
    // add: a total written over the other's made old drops look new.
    stats.preview_dropped_frames = if preview_presenting {
        stats
            .preview_dropped_frames
            .saturating_add(new_dropped_frames)
    } else {
        0
    };
    // This window's rates, never the run's total: one skipped tick used to name
    // the Preview as the slowdown until the run ended.
    let slow_below = f64::from(target_fps) * 0.9;
    stats.bottleneck = if preview_presenting
        && (render_fps < slow_below || late_fps > f64::from(target_fps) - slow_below)
    {
        DiagnosticBottleneck::Preview
    } else {
        DiagnosticBottleneck::None
    };
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[allow(clippy::too_many_arguments)]
pub fn apply_compositor_timing_stats(
    mut stats: DiagnosticStats,
    source_fetch_p95_ms: f64,
    scene_snapshot_p95_ms: f64,
    camera_frame_fetch_p95_ms: f64,
    screen_frame_fetch_p95_ms: f64,
    gpu_prepare_p95_ms: f64,
    gpu_source_texture_p95_ms: f64,
    gpu_command_wait_p95_ms: f64,
    gpu_total_p95_ms: f64,
    frame_store_publish_p95_ms: f64,
    tick_gap_p95_ms: f64,
    tick_gap_max_ms: f64,
) -> DiagnosticStats {
    stats.compositor_source_fetch_p95_ms = Some(source_fetch_p95_ms);
    stats.compositor_scene_snapshot_p95_ms = Some(scene_snapshot_p95_ms);
    stats.compositor_camera_frame_fetch_p95_ms = Some(camera_frame_fetch_p95_ms);
    stats.compositor_screen_frame_fetch_p95_ms = Some(screen_frame_fetch_p95_ms);
    stats.compositor_gpu_prepare_p95_ms = Some(gpu_prepare_p95_ms);
    stats.compositor_gpu_source_texture_p95_ms = Some(gpu_source_texture_p95_ms);
    stats.compositor_gpu_command_wait_p95_ms = Some(gpu_command_wait_p95_ms);
    stats.compositor_gpu_total_p95_ms = Some(gpu_total_p95_ms);
    stats.compositor_frame_store_publish_p95_ms = Some(frame_store_publish_p95_ms);
    stats.compositor_tick_gap_p95_ms = Some(tick_gap_p95_ms);
    stats.compositor_tick_gap_max_ms = Some(tick_gap_max_ms);
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

pub fn apply_compositor_source_import_stats(
    mut stats: DiagnosticStats,
    source_import: CompositorSourceImportStats,
    source_import_p95_ms: f64,
) -> DiagnosticStats {
    stats.compositor_source_iosurface_import_frames = source_import.iosurface_frames;
    stats.compositor_source_cvpixelbuffer_import_frames = source_import.cvpixelbuffer_frames;
    stats.compositor_source_byte_upload_frames = source_import.byte_upload_frames;
    stats.compositor_source_capture_texture_reuses = source_import.capture_texture_reuses;
    stats.compositor_camera_source_capture_texture_reuses =
        source_import.camera_capture_texture_reuses;
    stats.compositor_screen_source_capture_texture_reuses =
        source_import.screen_capture_texture_reuses;
    stats.compositor_source_texture_cache_flushes = source_import.texture_cache_flushes;
    stats.compositor_source_import_failures = source_import.import_failures;
    stats.compositor_camera_source_iosurface_import_frames = source_import.camera_iosurface_frames;
    stats.compositor_camera_source_cvpixelbuffer_import_frames =
        source_import.camera_cvpixelbuffer_frames;
    stats.compositor_camera_source_byte_upload_frames = source_import.camera_byte_upload_frames;
    stats.compositor_camera_source_import_failures = source_import.camera_import_failures;
    stats.compositor_screen_source_iosurface_import_frames = source_import.screen_iosurface_frames;
    stats.compositor_screen_source_cvpixelbuffer_import_frames =
        source_import.screen_cvpixelbuffer_frames;
    stats.compositor_screen_source_byte_upload_frames = source_import.screen_byte_upload_frames;
    stats.compositor_screen_source_import_failures = source_import.screen_import_failures;
    stats.compositor_source_import_p95_ms = Some(source_import_p95_ms);
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Default)]
pub struct CompositorOutsideRenderTimingStats {
    pub live_source_refresh_p95_ms: Option<f64>,
    pub preview_surface_progress_p95_ms: Option<f64>,
    pub compositor_status_progress_p95_ms: Option<f64>,
    pub preview_surface_lock_contentions: u64,
    pub compositor_status_lock_contentions: u64,
}

pub fn apply_compositor_outside_render_timing_stats(
    mut stats: DiagnosticStats,
    timings: CompositorOutsideRenderTimingStats,
) -> DiagnosticStats {
    stats.compositor_live_source_refresh_p95_ms = timings.live_source_refresh_p95_ms;
    stats.compositor_preview_surface_progress_p95_ms = timings.preview_surface_progress_p95_ms;
    stats.compositor_status_progress_p95_ms = timings.compositor_status_progress_p95_ms;
    stats.compositor_preview_surface_lock_contentions = timings.preview_surface_lock_contentions;
    stats.compositor_status_lock_contentions = timings.compositor_status_lock_contentions;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CompositorLiveSourceFetchStats {
    pub camera_try_lock_misses: u64,
    pub screen_try_lock_misses: u64,
    pub camera_blocking_refreshes: u64,
    pub screen_blocking_refreshes: u64,
    pub camera_fresh_serves: u64,
    pub camera_held_serves: u64,
    pub camera_served_age_max_ms: u64,
    pub screen_fresh_serves: u64,
    pub screen_held_serves: u64,
    pub screen_served_age_max_ms: u64,
}

pub fn apply_compositor_live_source_fetch_stats(
    mut stats: DiagnosticStats,
    fetch: CompositorLiveSourceFetchStats,
) -> DiagnosticStats {
    stats.compositor_camera_source_try_lock_misses = fetch.camera_try_lock_misses;
    stats.compositor_screen_source_try_lock_misses = fetch.screen_try_lock_misses;
    stats.compositor_camera_source_blocking_refreshes = fetch.camera_blocking_refreshes;
    stats.compositor_screen_source_blocking_refreshes = fetch.screen_blocking_refreshes;
    stats.compositor_camera_source_fresh_serves = fetch.camera_fresh_serves;
    stats.compositor_camera_source_held_serves = fetch.camera_held_serves;
    stats.compositor_camera_source_served_age_max_ms = fetch.camera_served_age_max_ms;
    stats.compositor_screen_source_fresh_serves = fetch.screen_fresh_serves;
    stats.compositor_screen_source_held_serves = fetch.screen_held_serves;
    stats.compositor_screen_source_served_age_max_ms = fetch.screen_served_age_max_ms;
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Publishes the capture-health monitor's verdict: the currently degraded
/// stage label, or `None` while the pipeline is healthy (field omitted on the
/// wire — see the serde note on the struct field).
pub fn apply_capture_health(
    mut stats: DiagnosticStats,
    degraded_stage: Option<&'static str>,
) -> DiagnosticStats {
    if degraded_stage.is_some_and(capture_stage_disturbs_screen) {
        mark_session_capture_disturbed();
    }
    stats.capture_pipeline_degraded_stage = degraded_stage.map(str::to_string);
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Mirrors the authoritative recovery coordinator into the broad diagnostics
/// snapshot. Idle values are omitted, and an invalid duration is discarded at
/// this boundary instead of becoming JSON `null` in a strict renderer schema.
pub fn apply_capture_recovery_status(
    mut stats: DiagnosticStats,
    status: &CaptureRecoveryStatus,
) -> DiagnosticStats {
    if status.phase == CaptureRecoveryPhase::Idle {
        stats.capture_recovery_phase = None;
        stats.capture_recovery_source = None;
        stats.capture_recovery_attempts = None;
        stats.capture_recovery_last_error = None;
        stats.capture_recovery_last_duration_ms = None;
    } else {
        mark_session_capture_disturbed();
        stats.capture_recovery_phase = Some(status.phase);
        stats.capture_recovery_source = status.source;
        stats.capture_recovery_attempts = (status.attempts > 0).then_some(status.attempts);
        stats.capture_recovery_last_error = status.last_error.clone();
        stats.capture_recovery_last_duration_ms = status
            .last_duration_ms
            .filter(|duration| duration.is_finite() && *duration >= 0.0);
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Coverage at or below this fraction of real-time is treated as a mic capture gap.
const AUDIO_COVERAGE_MIN: f64 = 0.9;

pub fn apply_audio_stats(
    mut stats: DiagnosticStats,
    captured_frames: u64,
    dropped_frames: u64,
    capture_coverage: Option<f64>,
    live_peak: Option<f32>,
) -> DiagnosticStats {
    stats.mic_captured_frames = Some(captured_frames);
    stats.mic_dropped_frames = dropped_frames;
    // Live meter reading for the Studio mixer: derived from frames the session
    // already captures (no extra device open). None clears the meter at stop.
    match live_peak {
        Some(peak) => {
            let peak_db = crate::audio::amplitude_to_db(peak);
            stats.mic_live_peak_db = Some(f64::from(peak_db));
            stats.mic_live_level = Some(crate::audio::db_to_level(peak_db));
        }
        None => {
            stats.mic_live_peak_db = None;
            stats.mic_live_level = None;
        }
    }
    // Only overwrite coverage when the sampler has a meaningful value (post-warmup), so a
    // final at-stop snapshot (None) preserves the last live reading.
    if capture_coverage.is_some() {
        stats.mic_capture_coverage = capture_coverage;
    }
    let coverage_gap = capture_coverage.is_some_and(|coverage| coverage < AUDIO_COVERAGE_MIN);
    if dropped_frames > 0 || coverage_gap {
        stats.bottleneck = DiagnosticBottleneck::Audio;
    }
    stats.updated_at = Utc::now().to_rfc3339();
    stats
}

/// Plan 069: the system-audio meter and mix counters from the session bus.
/// The live meter is omitted (never null) while no system source is
/// attached; `None` (no session bus) omits every system field.
pub fn apply_system_audio_stats(
    mut stats: DiagnosticStats,
    system: Option<&crate::session_audio::SystemAudioObservation>,
) -> DiagnosticStats {
    let meter = system
        .filter(|system| system.attached)
        .map(|system| crate::audio::amplitude_to_db(system.live_peak));
    stats.system_audio_live_peak_db = meter.map(f64::from);
    stats.system_audio_live_level = meter.map(crate::audio::db_to_level);
    stats.system_audio_active = system.map(|system| system.attached);
    stats.system_audio_captured_frames = system.map(|system| system.captured_frames);
    stats.audio_mix_clipped_samples = system.map(|system| system.mix_clipped_samples);
    stats
}

/// The slowest stage right now. `dropped_frames_since_last_sample` is the
/// growth of the encoder's drop counter since the previous sample, never the
/// session total (#981): a stuck total would name the encoder for the rest of
/// the run after one drop. The cumulative view lives in
/// `classify_recording_risk`, where a defect the file has taken on must stay.
pub fn classify_bottleneck(
    capture_fps: Option<f64>,
    render_fps: Option<f64>,
    encoder_speed: Option<f64>,
    dropped_frames_since_last_sample: u64,
    mic_dropped_frames: u64,
    target_fps: u32,
    device_disconnected: bool,
) -> DiagnosticBottleneck {
    if device_disconnected {
        return DiagnosticBottleneck::Device;
    }
    if mic_dropped_frames > 0 {
        return DiagnosticBottleneck::Audio;
    }
    if encoder_speed.is_some_and(|speed| speed < 0.98) {
        return DiagnosticBottleneck::Encoder;
    }
    if capture_fps.is_some_and(|fps| fps < f64::from(target_fps) * 0.9) {
        return DiagnosticBottleneck::Capture;
    }
    if render_fps.is_some_and(|fps| fps < f64::from(target_fps) * 0.9) {
        return DiagnosticBottleneck::Render;
    }
    if dropped_frames_since_last_sample > 0 {
        return DiagnosticBottleneck::Encoder;
    }
    if capture_fps.is_some() || render_fps.is_some() || encoder_speed.is_some() {
        return DiagnosticBottleneck::None;
    }

    DiagnosticBottleneck::Unknown
}

pub fn permission_pane_for_log(code: &str, message: &str) -> Option<PermissionPane> {
    let normalized = format!("{code} {message}").to_lowercase();
    if normalized.contains("screen")
        || normalized.contains("screencapture")
        || normalized.contains("screen capture")
        || normalized.contains("screen recording")
    {
        return Some(PermissionPane::ScreenRecording);
    }
    if normalized.contains("camera") || normalized.contains("video device") {
        return Some(PermissionPane::Camera);
    }
    if normalized.contains("microphone")
        || normalized.contains("mic")
        || normalized.contains("audio device")
    {
        return Some(PermissionPane::Microphone);
    }
    if normalized.contains("permission") || normalized.contains("privacy") {
        return Some(PermissionPane::Privacy);
    }

    None
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct RuntimeResourceSnapshot {
    backend_rss_bytes: Option<u64>,
    active_ffmpeg_processes: u64,
    active_ffprobe_processes: u64,
}

const RUNTIME_RESOURCE_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct RuntimeResourceSampler {
    latest: Arc<RwLock<RuntimeResourceSnapshot>>,
}

impl RuntimeResourceSampler {
    fn start() -> Self {
        let latest = Arc::new(RwLock::new(RuntimeResourceSnapshot::default()));
        let writer = Arc::clone(&latest);
        std::thread::Builder::new()
            .name("videorc-resource-sampler".to_string())
            .spawn(move || {
                loop {
                    let next = collect_runtime_resource_snapshot();
                    *writer
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
                    std::thread::sleep(RUNTIME_RESOURCE_SAMPLE_INTERVAL);
                }
            })
            .expect("runtime resource sampler thread should start");
        Self { latest }
    }

    fn snapshot(&self) -> RuntimeResourceSnapshot {
        self.latest
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

static RUNTIME_RESOURCE_SAMPLER: OnceLock<RuntimeResourceSampler> = OnceLock::new();

fn runtime_resource_sampler() -> &'static RuntimeResourceSampler {
    RUNTIME_RESOURCE_SAMPLER.get_or_init(RuntimeResourceSampler::start)
}

/// Cached backend RSS and owned FFmpeg process count for the metrics journal
/// (plan 166 S1). A read of the sampler's last snapshot: never spawns `ps`.
pub(crate) fn runtime_resource_counts() -> (Option<u64>, u64) {
    let snapshot = runtime_resource_sampler().snapshot();
    (snapshot.backend_rss_bytes, snapshot.active_ffmpeg_processes)
}

/// Starts the process-wide sampler before request handling begins. Runtime diagnostics then
/// perform only a cached read: preview-present reports never launch `ps` themselves.
pub fn start_runtime_resource_sampler() {
    let _ = runtime_resource_sampler();
}

fn collect_runtime_resource_snapshot() -> RuntimeResourceSnapshot {
    let backend_pid = std::process::id();
    // Plan 191: one `ps -axo` sample reads every process on the machine and costs
    // ~40 ms of CPU, ~32 ms of it system time (measured), so forking it every second
    // burned ~4% of a core for as long as the app was open. On macOS libproc reads
    // the same rows for the backend's own process tree in ~35 µs, with `ps` kept as
    // the fallback for any sample libproc cannot take. Windows has no `ps` (every
    // sample read zero FFmpeg processes and no memory, and a 0.36.0 tester's support
    // bundle carried exactly that), so it asks the system for its list and never forks.
    // Linux reads `/proc` for the same tree (plan 280): `ps` cost ~7 ms of CPU a
    // second there with 700 processes, and stays the fallback.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        if let Some(rows) = collect_native_process_rows() {
            return runtime_resource_snapshot_from_rows(&rows, backend_pid);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let sampled = collect_windows_process_rows();
        let mut log = WINDOWS_SAMPLE_FAILURE_LOG
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match sampled {
            Ok(rows) => {
                if log.succeeded() {
                    tracing::info!("Windows resource sampling works again");
                }
                runtime_resource_snapshot_from_rows(&rows, backend_pid)
            }
            Err(error) => {
                // A failed sample reads as no memory and no FFmpeg processes;
                // say so, so Diagnostics' zeros are not taken as the truth.
                if let Some(skipped) = log.failed(std::time::Instant::now()) {
                    tracing::warn!(
                        "Windows resource sampling failed: {error} ({skipped} more since the last report)"
                    );
                }
                RuntimeResourceSnapshot::default()
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    collect_ps_runtime_resource_snapshot(backend_pid)
}

#[cfg(not(target_os = "windows"))]
fn collect_ps_runtime_resource_snapshot(backend_pid: u32) -> RuntimeResourceSnapshot {
    let output = Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,comm="])
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        _ => return RuntimeResourceSnapshot::default(),
    };
    parse_runtime_resource_snapshot(&String::from_utf8_lossy(&output.stdout), backend_pid)
}

#[derive(Debug)]
struct ProcessSampleRow {
    pid: u32,
    parent_pid: u32,
    rss_kib: u64,
    command: String,
}

#[cfg(any(not(target_os = "windows"), test))]
fn parse_runtime_resource_snapshot(output: &str, backend_pid: u32) -> RuntimeResourceSnapshot {
    let rows = output
        .lines()
        .filter_map(parse_process_sample_row)
        .collect::<Vec<_>>();
    runtime_resource_snapshot_from_rows(&rows, backend_pid)
}

/// The one aggregation both collectors feed: the backend's own RSS, plus the FFmpeg
/// and FFprobe processes anywhere in its descendant tree.
fn runtime_resource_snapshot_from_rows(
    rows: &[ProcessSampleRow],
    backend_pid: u32,
) -> RuntimeResourceSnapshot {
    let mut owned_pids = std::collections::HashSet::from([backend_pid]);
    loop {
        let previous_len = owned_pids.len();
        for row in rows {
            if owned_pids.contains(&row.parent_pid) {
                owned_pids.insert(row.pid);
            }
        }
        if owned_pids.len() == previous_len {
            break;
        }
    }

    let mut snapshot = RuntimeResourceSnapshot {
        backend_rss_bytes: rows
            .iter()
            .find(|row| row.pid == backend_pid)
            .map(|row| row.rss_kib.saturating_mul(1024)),
        ..RuntimeResourceSnapshot::default()
    };
    for row in rows
        .iter()
        .filter(|row| row.pid != backend_pid && owned_pids.contains(&row.pid))
    {
        let executable = executable_stem(&row.command);
        if executable.eq_ignore_ascii_case("ffmpeg") {
            snapshot.active_ffmpeg_processes = snapshot.active_ffmpeg_processes.saturating_add(1);
        } else if executable.eq_ignore_ascii_case("ffprobe") {
            snapshot.active_ffprobe_processes = snapshot.active_ffprobe_processes.saturating_add(1);
        }
    }
    snapshot
}

/// The executable's name without its directory or a Windows `.exe` suffix:
/// `ffmpeg` for `/opt/ffmpeg`, `ffmpeg.exe` and `C:\vendor\FFMPEG.EXE` alike.
fn executable_stem(command: &str) -> &str {
    let command = command.trim();
    let name = command.rsplit(['/', '\\']).next().unwrap_or(command);
    match name.len().checked_sub(4) {
        Some(stem_len)
            if name.is_char_boundary(stem_len) && name[stem_len..].eq_ignore_ascii_case(".exe") =>
        {
            &name[..stem_len]
        }
        _ => name,
    }
}

#[cfg(any(not(target_os = "windows"), test))]
fn parse_process_sample_row(line: &str) -> Option<ProcessSampleRow> {
    let mut fields = line.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    let parent_pid = fields.next()?.parse().ok()?;
    let rss_kib = fields.next()?.parse().ok()?;
    let command = fields.collect::<Vec<_>>().join(" ");
    (!command.is_empty()).then_some(ProcessSampleRow {
        pid,
        parent_pid,
        rss_kib,
        command,
    })
}

/// This process and its live descendants on Windows, as the rows the `ps` collector
/// parses. One list ([`list_windows_processes`]) names every process with its
/// parent pid and executable name (`ffmpeg.exe`). Only the backend's own row carries a resident
/// size (its working set), the one size the snapshot needs. A Windows parent pid
/// is never cleared when the parent exits, and the number can be reused, so a
/// process joins the tree only when it is still running and started no earlier
/// than the parent that names it. `None` when the snapshot or the backend's own
/// row cannot be read.
#[cfg(target_os = "windows")]
fn collect_windows_process_rows() -> Result<Vec<ProcessSampleRow>, String> {
    let backend_pid = std::process::id();
    let listed = list_windows_processes()?;
    let rss_kib = windows_own_working_set_bytes()
        .map_err(|error| format!("reading the backend's working set failed: {error}"))?
        / 1024;
    windows_tree_rows(&listed, backend_pid, rss_kib, windows_running_process_start).ok_or_else(
        || {
            format!(
                "the backend (pid {backend_pid}) is missing from the {} listed processes, or its start time could not be read",
                listed.len()
            )
        },
    )
}

/// Every process as (pid, parent pid, executable name).
///
/// Windows 11 24H2 (26100.4770) added a list with only these fields, which
/// Microsoft recommends over the older ones. With 460 processes it takes
/// 0.3 ms of CPU. A Toolhelp snapshot, which also gathers every thread and its
/// times, takes 13 to 17 ms: 1.7% of a core at one a second, for as long as
/// the app is open. Older Windows refuses the class, and keeps Toolhelp.
#[cfg(target_os = "windows")]
fn list_windows_processes() -> Result<Vec<(u32, u32, String)>, String> {
    match list_windows_processes_basic() {
        Some(listed) => Ok(listed),
        None => list_windows_processes_toolhelp(),
    }
}

/// `None` when this Windows does not have the basic list, or it could not be
/// read this time. A list that is not the documented one, or leaves this
/// process out, is not asked for again.
#[cfg(target_os = "windows")]
fn list_windows_processes_basic() -> Option<Vec<(u32, u32, String)>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS,
    };
    use windows::Win32::Foundation::{
        STATUS_INFO_LENGTH_MISMATCH, STATUS_INVALID_INFO_CLASS, STATUS_NOT_IMPLEMENTED,
    };

    const SYSTEM_BASIC_PROCESS_INFORMATION: SYSTEM_INFORMATION_CLASS =
        SYSTEM_INFORMATION_CLASS(252);
    /// Room for some 100,000 processes: a larger answer is not a real one.
    const MAX_WORDS: usize = 16 * 1024 * 1024 / 8;
    static UNSUPPORTED: AtomicBool = AtomicBool::new(false);

    // The parser reads the 64-bit layout.
    if usize::BITS != 64 || UNSUPPORTED.load(Ordering::Relaxed) {
        return None;
    }
    // Eight-byte words, because the entries hold pointers.
    let mut words = vec![0_u64; 8 * 1024];
    // The list can grow between the refusal that names its size and the next
    // call, so ask again a few times with room to spare.
    for _ in 0..4 {
        let capacity = u32::try_from(words.len() * 8).ok()?;
        let mut written = 0_u32;
        // SAFETY: `words` is writable for `capacity` bytes.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_BASIC_PROCESS_INFORMATION,
                words.as_mut_ptr().cast(),
                capacity,
                &mut written,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            let wanted = words.len().max(written as usize / 8) + 2 * 1024;
            if wanted > MAX_WORDS {
                return None;
            }
            words.resize(wanted, 0);
            continue;
        }
        if status == STATUS_INVALID_INFO_CLASS || status == STATUS_NOT_IMPLEMENTED {
            UNSUPPORTED.store(true, Ordering::Relaxed);
        }
        if status.is_err() {
            return None;
        }
        // SAFETY: the words are initialized, and every byte value is a `u8`.
        let bytes = unsafe {
            std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), capacity.min(written) as usize)
        };
        let own_pid = std::process::id();
        let listed = parse_basic_processes(bytes, words.as_ptr() as u64)
            .filter(|listed| listed.iter().any(|(pid, _, _)| *pid == own_pid));
        if listed.is_none() {
            UNSUPPORTED.store(true, Ordering::Relaxed);
        }
        return listed;
    }
    None
}

/// Reads a 64-bit `SYSTEM_BASICPROCESS_INFORMATION` list which the system wrote
/// at address `base`. `None` when an entry or its name lies outside `list`:
/// the layout is not the documented one, so nothing in it can be trusted.
#[cfg(any(target_os = "windows", test))]
fn parse_basic_processes(list: &[u8], base: u64) -> Option<Vec<(u32, u32, String)>> {
    const ENTRY_LEN: usize = 48;
    let mut listed = Vec::new();
    let mut at = 0_usize;
    loop {
        let entry = list.get(at..at.checked_add(ENTRY_LEN)?)?;
        let long = |offset: usize| {
            u64::from_ne_bytes(entry[offset..offset + 8].try_into().expect("eight bytes"))
        };
        let next = u32::from_ne_bytes(entry[..4].try_into().expect("four bytes")) as usize;
        let name_len = usize::from(u16::from_ne_bytes([entry[32], entry[33]]));
        if name_len % 2 != 0 {
            return None;
        }
        // The idle process has no name.
        let name = if name_len == 0 {
            String::new()
        } else {
            let start = usize::try_from(long(40).checked_sub(base)?).ok()?;
            let units = list
                .get(start..start.checked_add(name_len)?)?
                .chunks_exact(2)
                .map(|unit| u16::from_ne_bytes([unit[0], unit[1]]))
                .collect::<Vec<_>>();
            String::from_utf16_lossy(&units)
        };
        listed.push((
            u32::try_from(long(8)).ok()?,
            u32::try_from(long(16)).ok()?,
            name,
        ));
        if next == 0 {
            return Some(listed);
        }
        at = at.checked_add(next)?;
    }
}

/// [`list_windows_processes`] on a Windows without the basic list.
#[cfg(target_os = "windows")]
fn list_windows_processes_toolhelp() -> Result<Vec<(u32, u32, String)>, String> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: a process snapshot has no preconditions; the handle is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| format!("the Toolhelp process snapshot failed: {error}"))?;
    let mut listed = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // ERROR_NO_MORE_FILES is the end of the list; any other error means the
    // list is incomplete, and a partial list must not pass for a sample.
    let ended = |step: &str, result: windows::core::Result<()>| match result {
        Ok(()) => Ok(false),
        Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => Ok(true),
        Err(error) => Err(format!("listing processes failed at {step}: {error}")),
    };
    // SAFETY: `entry.dwSize` is set as the API requires.
    let mut done = ended("Process32FirstW", unsafe {
        Process32FirstW(snapshot, &mut entry)
    });
    while let Ok(false) = done {
        let name_len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        listed.push((
            entry.th32ProcessID,
            entry.th32ParentProcessID,
            String::from_utf16_lossy(&entry.szExeFile[..name_len]),
        ));
        // SAFETY: as above.
        done = ended("Process32NextW", unsafe {
            Process32NextW(snapshot, &mut entry)
        });
    }
    // SAFETY: the snapshot handle is owned here and closed once, on every path.
    let _ = unsafe { CloseHandle(snapshot) };
    done?;
    Ok(listed)
}

/// The Windows sampler runs every second; a failure that persists would
/// otherwise log every second.
#[cfg(target_os = "windows")]
static WINDOWS_SAMPLE_FAILURE_LOG: std::sync::Mutex<SampleFailureLog> =
    std::sync::Mutex::new(SampleFailureLog::new());

#[cfg(any(target_os = "windows", test))]
const SAMPLE_FAILURE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

/// When a failing resource sample is reported: the first failure at once, then
/// at most once per [`SAMPLE_FAILURE_REPORT_INTERVAL`] with the count it held
/// back, and one line when samples work again.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug)]
struct SampleFailureLog {
    last_reported: Option<std::time::Instant>,
    held_back: u64,
    failing: bool,
}

#[cfg(any(target_os = "windows", test))]
impl SampleFailureLog {
    const fn new() -> Self {
        Self {
            last_reported: None,
            held_back: 0,
            failing: false,
        }
    }

    /// A failed sample. `Some(held back)` when it should be reported now.
    fn failed(&mut self, now: std::time::Instant) -> Option<u64> {
        self.failing = true;
        if let Some(at) = self.last_reported
            && now.saturating_duration_since(at) < SAMPLE_FAILURE_REPORT_INTERVAL
        {
            self.held_back += 1;
            return None;
        }
        self.last_reported = Some(now);
        Some(std::mem::take(&mut self.held_back))
    }

    /// A sample that worked. `true` when it ends a run of failures.
    fn succeeded(&mut self) -> bool {
        let recovered = self.failing;
        *self = Self::new();
        recovered
    }
}

/// `root` and the descendants a Windows process list names, given each running
/// process's start time (`running_start`, `None` once it has exited or cannot be
/// read). A process whose parent pid names an owned process joins the tree only
/// when it started no earlier than that parent: an older one names a parent pid
/// that has since been reused. `None` when `root` is not listed or not running.
#[cfg(any(target_os = "windows", test))]
fn windows_tree_rows(
    listed: &[(u32, u32, String)],
    root: u32,
    root_rss_kib: u64,
    mut running_start: impl FnMut(u32) -> Option<u64>,
) -> Option<Vec<ProcessSampleRow>> {
    let (_, root_parent, root_name) = listed.iter().find(|(pid, ..)| *pid == root)?;
    let mut rows = vec![ProcessSampleRow {
        pid: root,
        parent_pid: *root_parent,
        rss_kib: root_rss_kib,
        command: root_name.clone(),
    }];
    let mut started = std::collections::HashMap::from([(root, running_start(root)?)]);
    let mut parents = std::collections::VecDeque::from([root]);
    while let Some(parent) = parents.pop_front() {
        let parent_start = started[&parent];
        for (pid, _, name) in listed
            .iter()
            .filter(|(pid, parent_pid, _)| *parent_pid == parent && *pid != parent)
        {
            if started.contains_key(pid) {
                continue;
            }
            // An exited or unreadable process, or one older than the parent it
            // names, is not ours: leave it out, like a row missing from `ps`.
            let Some(start) = running_start(*pid) else {
                continue;
            };
            if start < parent_start {
                continue;
            }
            started.insert(*pid, start);
            rows.push(ProcessSampleRow {
                pid: *pid,
                parent_pid: parent,
                rss_kib: 0,
                command: name.clone(),
            });
            parents.push_back(*pid);
        }
    }
    Some(rows)
}

/// The backend's working set in bytes, Windows' resident size.
#[cfg(target_os = "windows")]
fn windows_own_working_set_bytes() -> std::io::Result<u64> {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo handle needs no closing, and `counters` is writable for `cb` bytes.
    let filled =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if filled.as_bool() {
        Ok(counters.WorkingSetSize as u64)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// When a still-running process started, in FILETIME ticks. `None` when it
/// cannot be opened or has already exited (its handle is signaled).
#[cfg(target_os = "windows")]
fn windows_running_process_start(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };

    // SAFETY: opening a process for query and wait has no preconditions; the
    // handle is closed below.
    let process = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .ok()?;
    // SAFETY: a zero-timeout wait on an owned process handle only polls it.
    let running = unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT;
    let (mut created, mut exited) = (FILETIME::default(), FILETIME::default());
    let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
    // SAFETY: every out pointer is a writable FILETIME.
    let times =
        unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    // SAFETY: the handle is owned here and closed once.
    let _ = unsafe { CloseHandle(process) };
    times.ok()?;
    running.then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// This process and its live descendants, read from libproc as the rows the `ps`
/// collector parses: `rss_kib` is the resident size in KiB and `command` names the
/// executable. `None` when libproc cannot read this process itself, so the sample
/// falls back to `ps`.
#[cfg(target_os = "macos")]
fn collect_native_process_rows() -> Option<Vec<ProcessSampleRow>> {
    let backend_pid = std::process::id();
    let root = libc::pid_t::try_from(backend_pid).ok()?;
    let mut rows = vec![ProcessSampleRow {
        pid: backend_pid,
        // SAFETY: getppid has no preconditions and cannot fail.
        parent_pid: unsafe { libc::getppid() } as u32,
        rss_kib: native_resident_size_bytes(root)? / 1024,
        command: native_process_name(root)?,
    }];
    let mut visited = std::collections::HashSet::from([root]);
    let mut parents = std::collections::VecDeque::from([root]);
    while let Some(parent) = parents.pop_front() {
        let children = match native_child_pids(parent) {
            Some(children) => children,
            // Without our own children every count would read zero: use `ps`.
            None if parent == root => return None,
            None => continue,
        };
        for child in children {
            if !visited.insert(child) {
                continue;
            }
            // A pid that exits mid-walk has no name left: skip it, like a row missing
            // from `ps` output. Zombies land here too (`ps` shows them as `<defunct>`).
            let Some(command) = native_process_name(child) else {
                continue;
            };
            rows.push(ProcessSampleRow {
                pid: child as u32,
                parent_pid: parent as u32,
                rss_kib: native_resident_size_bytes(child).map_or(0, |bytes| bytes / 1024),
                command,
            });
            parents.push_back(child);
        }
    }
    Some(rows)
}

/// This process and its live descendants on Linux, as the rows the `ps` collector
/// parses. The kernel lists a process's children per thread
/// (`/proc/<pid>/task/<tid>/children`), so only this tree is read, never the whole
/// machine. `None` when this process or its children cannot be read (a kernel
/// without `CONFIG_PROC_CHILDREN`), so the sample falls back to `ps`.
#[cfg(target_os = "linux")]
fn collect_native_process_rows() -> Option<Vec<ProcessSampleRow>> {
    // SAFETY: sysconf has no preconditions.
    let page_kib = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()? / 1024;
    let row = |pid: u32| {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        parse_proc_stat_row(&String::from_utf8_lossy(&stat), page_kib)
    };
    let backend_pid = std::process::id();
    let mut rows = vec![row(backend_pid)?];
    let mut visited = std::collections::HashSet::from([backend_pid]);
    let mut parents = std::collections::VecDeque::from([backend_pid]);
    while let Some(parent) = parents.pop_front() {
        let children = match proc_child_pids(parent) {
            Some(children) => children,
            // Without our own children every count would read zero: use `ps`.
            None if parent == backend_pid => return None,
            None => continue,
        };
        for child in children {
            if !visited.insert(child) {
                continue;
            }
            // Exited since it was listed, or a zombie (`ps` shows it as `<defunct>`).
            let Some(row) = row(child) else {
                continue;
            };
            // Its number was taken by a stranger since it was listed.
            if row.parent_pid != parent {
                continue;
            }
            rows.push(row);
            parents.push_back(child);
        }
    }
    Some(rows)
}

/// The direct children of every thread of `parent`; `None` when no thread's list
/// can be read.
#[cfg(target_os = "linux")]
fn proc_child_pids(parent: u32) -> Option<Vec<u32>> {
    let mut read_one = false;
    let mut children = Vec::new();
    for thread in std::fs::read_dir(format!("/proc/{parent}/task"))
        .ok()?
        .flatten()
    {
        if let Ok(listed) = std::fs::read_to_string(thread.path().join("children")) {
            read_one = true;
            children.extend(
                listed
                    .split_ascii_whitespace()
                    .filter_map(|pid| pid.parse::<u32>().ok()),
            );
        }
    }
    read_one.then_some(children)
}

/// One `/proc/<pid>/stat` line as a row; `None` for a zombie or a dead process.
/// The name is in parentheses and may hold spaces and parentheses itself, so the
/// fields are counted from its last closing one.
#[cfg(target_os = "linux")]
fn parse_proc_stat_row(stat: &str, page_kib: u64) -> Option<ProcessSampleRow> {
    let (head, fields) = stat.rsplit_once(')')?;
    let (pid, command) = head.split_once('(')?;
    // From the state on: ppid is the next field, rss (in pages) the 22nd.
    let mut fields = fields.split_ascii_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    let parent_pid = fields.next()?.parse().ok()?;
    let rss_pages: u64 = fields.nth(19)?.parse().ok()?;
    Some(ProcessSampleRow {
        pid: pid.trim().parse().ok()?,
        parent_pid,
        rss_kib: rss_pages.saturating_mul(page_kib),
        command: command.to_string(),
    })
}

/// Resident size in bytes. `ps` prints the same field, in KiB.
#[cfg(target_os = "macos")]
fn native_resident_size_bytes(pid: libc::pid_t) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: `info` is writable for `size` bytes, the exact size of proc_taskinfo.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if filled != size {
        return None;
    }
    // SAFETY: an all-zero proc_taskinfo is valid, and libproc filled every byte.
    Some(unsafe { info.assume_init() }.pti_resident_size)
}

/// The name the kernel keeps from the executable's file name at exec: `ffmpeg` for
/// the bundled `…/ffmpeg`, the same file name `ps` shows in its `comm` column. Unlike
/// `proc_pidpath`, it still reads after the binary is replaced on disk.
#[cfg(target_os = "macos")]
fn native_process_name(pid: libc::pid_t) -> Option<String> {
    // proc_name copies a 32-byte field; the byte held back stays NUL either way.
    let mut buffer = [0u8; 64];
    // SAFETY: `buffer` is writable for the length passed.
    let len =
        unsafe { libc::proc_name(pid, buffer.as_mut_ptr().cast(), (buffer.len() - 1) as u32) };
    if len <= 0 {
        return None;
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&buffer)
        .ok()?
        .to_string_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}

/// The most direct children one sample reads for a single parent.
#[cfg(target_os = "macos")]
const NATIVE_CHILD_PID_LIMIT: usize = 1 << 16;

/// Direct children of `parent`, or `None` when libproc reports an error.
#[cfg(target_os = "macos")]
fn native_child_pids(parent: libc::pid_t) -> Option<Vec<libc::pid_t>> {
    let mut capacity = 64;
    loop {
        let mut buffer: Vec<libc::pid_t> = vec![0; capacity];
        let size = libc::c_int::try_from(capacity * std::mem::size_of::<libc::pid_t>()).ok()?;
        // SAFETY: errno is this thread's own slot. libproc reports an empty list and a
        // failure both as 0, so errno is what tells them apart.
        unsafe { *libc::__error() = 0 };
        // SAFETY: `buffer` is writable for `size` bytes.
        let listed = unsafe { libc::proc_listchildpids(parent, buffer.as_mut_ptr().cast(), size) };
        if listed < 0 || (listed == 0 && std::io::Error::last_os_error().raw_os_error() != Some(0))
        {
            return None;
        }
        // Current macOS returns a count of pids; older releases returned bytes. The
        // buffer starts zeroed and no child is pid 0, so reading up to the larger
        // figure and dropping zeros is right under either convention.
        let filled = (listed as usize).min(capacity);
        let children = buffer[..filled]
            .iter()
            .copied()
            .filter(|pid| *pid > 0)
            .collect::<Vec<_>>();
        // A full buffer may have cut the list short: read again with more room.
        if children.len() < capacity || capacity >= NATIVE_CHILD_PID_LIMIT {
            return Some(children);
        }
        capacity *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        PreviewCameraState, PreviewScreenSourceKind, PreviewScreenState, RecordingTimelineMark,
    };

    #[test]
    fn preview_transport_counters_track_each_route_independently() {
        let counters = PreviewTransportCounters::new();
        counters.record_camera_png();
        counters.record_camera_png();
        counters.record_screen_png();
        counters.record_production_png();
        counters.record_camera_bmp();
        counters.record_screen_bmp();
        counters.record_live_jpeg();
        counters.record_live_mjpeg();
        counters.record_live_mjpeg();
        counters.record_live_mjpeg();
        let snapshot = counters.snapshot();
        assert_eq!(snapshot.camera_png, 2);
        assert_eq!(snapshot.screen_png, 1);
        assert_eq!(snapshot.production_png, 1);
        assert_eq!(snapshot.camera_bmp, 1);
        assert_eq!(snapshot.screen_bmp, 1);
        assert_eq!(snapshot.live_jpeg, 1);
        assert_eq!(snapshot.live_mjpeg, 3);
    }

    #[test]
    fn process_snapshot_uses_one_backend_owned_descendant_tree() {
        let snapshot = parse_runtime_resource_snapshot(
            " 100 1 4096 /opt/videorc-backend\n\
             101 100 1024 /opt/ffmpeg\n\
             102 101 512 /opt/ffprobe\n\
             200 1 9999 /other/ffmpeg\n\
             malformed row\n",
            100,
        );

        assert_eq!(snapshot.backend_rss_bytes, Some(4096 * 1024));
        assert_eq!(snapshot.active_ffmpeg_processes, 1);
        assert_eq!(snapshot.active_ffprobe_processes, 1);
    }

    #[test]
    fn windows_executable_names_count_as_ffmpeg_and_ffprobe() {
        assert_eq!(executable_stem("ffmpeg.exe"), "ffmpeg");
        assert_eq!(executable_stem(r"C:\vendor\bin\FFPROBE.EXE"), "FFPROBE");
        assert_eq!(executable_stem("/opt/ffmpeg"), "ffmpeg");
        assert_eq!(executable_stem(".exe"), "");
        assert_eq!(executable_stem("ffmpeg-capture.exe"), "ffmpeg-capture");

        let snapshot = runtime_resource_snapshot_from_rows(
            &[
                row(100, 4, 2048, "videorc-backend.exe"),
                row(101, 100, 0, "ffmpeg.exe"),
                row(102, 100, 0, "FFMPEG.EXE"),
                row(103, 101, 0, "ffprobe.exe"),
                // The capture worker is not an FFmpeg encoder process.
                row(104, 100, 0, "ffmpeg-capture.exe"),
                row(200, 4, 0, "ffmpeg.exe"),
            ],
            100,
        );
        assert_eq!(snapshot.backend_rss_bytes, Some(2048 * 1024));
        assert_eq!(snapshot.active_ffmpeg_processes, 2);
        assert_eq!(snapshot.active_ffprobe_processes, 1);
    }

    #[test]
    fn sample_failures_report_at_once_then_once_a_minute_and_say_when_they_end() {
        let start = std::time::Instant::now();
        let mut log = SampleFailureLog::new();
        assert!(!log.succeeded(), "no failure to recover from");
        assert_eq!(log.failed(start), Some(0), "the first failure is reported");
        for second in 1..60 {
            assert_eq!(log.failed(start + Duration::from_secs(second)), None);
        }
        assert_eq!(
            log.failed(start + Duration::from_secs(60)),
            Some(59),
            "a minute on, with the failures it held back"
        );
        assert_eq!(log.failed(start + Duration::from_secs(61)), None);
        assert!(log.succeeded(), "the first good sample ends the run");
        assert!(!log.succeeded(), "and only once");
        assert_eq!(
            log.failed(start + Duration::from_secs(62)),
            Some(0),
            "a new run of failures is reported at once"
        );
    }

    /// One entry of the system's basic process list, its name right after it.
    fn basic_process_entry(at: u64, next: u32, pid: u64, parent: u64, name: &str) -> Vec<u8> {
        let units = name.encode_utf16().collect::<Vec<_>>();
        let name_len = u16::try_from(units.len() * 2).unwrap();
        let mut entry = Vec::new();
        entry.extend(next.to_ne_bytes());
        entry.extend([0; 4]);
        entry.extend(pid.to_ne_bytes());
        entry.extend(parent.to_ne_bytes());
        entry.extend(7_u64.to_ne_bytes()); // the sequence number
        entry.extend(name_len.to_ne_bytes());
        entry.extend(name_len.to_ne_bytes());
        entry.extend([0; 4]);
        entry.extend((if units.is_empty() { 0 } else { at + 48 }).to_ne_bytes());
        entry.extend(units.iter().flat_map(|unit| unit.to_ne_bytes()));
        entry.resize(entry.len().next_multiple_of(8), 0);
        entry
    }

    #[test]
    fn a_basic_process_list_is_read_whole_or_not_at_all() {
        let base = 0x7ff0_0000_1000_u64;
        let mut list = basic_process_entry(base, 48, 0, 0, "");
        list.extend(basic_process_entry(base + 48, 72, 100, 4, "ffmpeg.exe"));
        list.extend(basic_process_entry(base + 120, 0, 101, 100, "ä.exe"));
        assert_eq!(
            parse_basic_processes(&list, base),
            Some(vec![
                (0, 0, String::new()),
                (100, 4, "ffmpeg.exe".into()),
                (101, 100, "ä.exe".into()),
            ])
        );
        // Cut short, a name outside the list, and a next entry outside it.
        assert_eq!(parse_basic_processes(&[], base), None);
        assert_eq!(parse_basic_processes(&list[..150], base), None);
        assert_eq!(parse_basic_processes(&list, base + 0x1000), None);
        assert_eq!(parse_basic_processes(&list, base - 0x1000), None);
        // Names are UTF-16: an odd length is not one.
        let mut odd = list.clone();
        odd[48 + 32] -= 1;
        assert_eq!(parse_basic_processes(&odd, base), None);
        let mut wild = list.clone();
        wild[..4].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(parse_basic_processes(&wild, base), None);
    }

    #[test]
    fn windows_tree_rows_leave_out_reused_parent_pids_and_exited_processes() {
        let listed = [
            (0, 0, "[System Process]".to_string()),
            (100, 4, "videorc-backend.exe".to_string()),
            // Ours: started after the backend, and its own child after it.
            (101, 100, "ffmpeg.exe".to_string()),
            (102, 101, "ffprobe.exe".to_string()),
            // Names pid 100 but is older than the backend: an earlier process
            // that held pid 100 started it.
            (103, 100, "ffmpeg.exe".to_string()),
            // Exited between the snapshot and the start-time read.
            (104, 100, "ffmpeg.exe".to_string()),
            (200, 4, "ffmpeg.exe".to_string()),
        ];
        let starts = std::collections::HashMap::from([
            (100, 50),
            (101, 60),
            (102, 70),
            (103, 10),
            (200, 55),
        ]);
        let rows = windows_tree_rows(&listed, 100, 2048, |pid| starts.get(&pid).copied())
            .expect("the backend is listed and running");

        let pids = rows.iter().map(|row| row.pid).collect::<Vec<_>>();
        assert_eq!(pids, vec![100, 101, 102]);
        assert_eq!(rows[0].rss_kib, 2048);
        assert_eq!(rows[2].parent_pid, 101);
        let snapshot = runtime_resource_snapshot_from_rows(&rows, 100);
        assert_eq!(snapshot.active_ffmpeg_processes, 1);
        assert_eq!(snapshot.active_ffprobe_processes, 1);

        assert!(windows_tree_rows(&listed, 300, 0, |_| Some(1)).is_none());
        assert!(windows_tree_rows(&listed, 100, 0, |_| None).is_none());
    }

    fn row(pid: u32, parent_pid: u32, rss_kib: u64, command: &str) -> ProcessSampleRow {
        ProcessSampleRow {
            pid,
            parent_pid,
            rss_kib,
            command: command.to_string(),
        }
    }

    #[test]
    fn applying_a_cached_resource_sample_never_collects_processes() {
        let mut stats = idle_diagnostics();
        apply_runtime_resource_snapshot_value(
            &mut stats,
            RuntimeResourceSnapshot {
                backend_rss_bytes: Some(42),
                active_ffmpeg_processes: 2,
                active_ffprobe_processes: 3,
            },
        );

        assert_eq!(stats.backend_rss_bytes, Some(42));
        assert_eq!(stats.active_ffmpeg_processes, 2);
        assert_eq!(stats.active_ffprobe_processes, 3);
    }

    /// Kills and reaps a test's child (and removes its scratch directory) even when an
    /// assertion fails first.
    struct OwnedTestChild {
        child: std::process::Child,
        /// Removed after `drop` has reaped the child.
        _scratch_dir: Option<ScratchDir>,
    }

    /// Removes its folder on every way out, also when a step before the child
    /// starts fails.
    struct ScratchDir(std::path::PathBuf);

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// This test program under the bundled binary's file name, in a folder of
    /// its own. With its debuginfo the program is far over 1 GB, and a copy in
    /// a `/tmp` held in memory filled it for the whole computer. So Linux gets
    /// a hard link beside the program, which takes no space. macOS copies: its
    /// copy is an APFS clone, and a path read back from a hard link there may
    /// be the other name.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn this_program_named(name: &str) -> (std::path::PathBuf, ScratchDir) {
        let program = std::env::current_exe().unwrap();
        let folder = format!("videorc-native-sampler-{}", uuid::Uuid::new_v4());
        let parent = if cfg!(target_os = "linux") {
            program.parent().unwrap().to_path_buf()
        } else {
            std::env::temp_dir()
        };
        let scratch_dir = ScratchDir(parent.join(folder));
        std::fs::create_dir_all(&scratch_dir.0).unwrap();
        let named = scratch_dir.0.join(name);
        if !cfg!(target_os = "linux") || std::fs::hard_link(&program, &named).is_err() {
            std::fs::copy(&program, &named).unwrap();
        }
        (named, scratch_dir)
    }

    impl Drop for OwnedTestChild {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn executable_file_name(command: &str) -> Option<&str> {
        std::path::Path::new(command)
            .file_name()
            .and_then(|name| name.to_str())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_proc_stat_line_reads_as_a_row_and_a_zombie_as_none() {
        let stat = |state: &str| {
            format!(
                "42 (a (b) c) {state} 7 42 42 0 -1 4194304 1 0 0 0 5 6 0 0 20 0 9 0 777 123456 250 \
                 18446744073709551615 1 1"
            )
        };
        let row = parse_proc_stat_row(&stat("S"), 4).expect("a live process");
        assert_eq!((row.pid, row.parent_pid, row.rss_kib), (42, 7, 1000));
        assert_eq!(row.command, "a (b) c");
        assert!(parse_proc_stat_row(&stat("Z"), 4).is_none());
        assert!(parse_proc_stat_row("42 (cut", 4).is_none());
    }

    /// The native rows once the child has its own name: on Linux spawn() can
    /// return a moment before that.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn native_rows_once_named(pid: u32, name: &str) -> Vec<ProcessSampleRow> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let rows =
                collect_native_process_rows().expect("the native sampler reads this process");
            let named = rows
                .iter()
                .any(|row| row.pid == pid && executable_file_name(&row.command) == Some(name));
            if named || std::time::Instant::now() >= deadline {
                return rows;
            }
            std::thread::yield_now();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn native_process_rows_read_own_rss_and_a_spawned_child() {
        let sleeper = OwnedTestChild {
            child: Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .expect("spawn /bin/sleep"),
            _scratch_dir: None,
        };
        let own_pid = std::process::id();

        let rows = native_rows_once_named(sleeper.child.id(), "sleep");

        let own = rows.iter().find(|row| row.pid == own_pid).expect("own row");
        assert!(own.rss_kib > 0, "own resident size is sampled");
        let child = rows
            .iter()
            .find(|row| row.pid == sleeper.child.id())
            .expect("the spawned child is sampled");
        assert_eq!(child.parent_pid, own_pid);
        assert_eq!(executable_file_name(&child.command), Some("sleep"));
    }

    /// Stands in for a bundled `ffmpeg` child: blocks until its parent test kills it.
    #[test]
    #[ignore = "ffmpeg-named child fixture launched explicitly by the native sampler test"]
    fn ffmpeg_named_child_fixture() {
        if std::env::var_os("VIDEORC_FFMPEG_NAMED_CHILD_FIXTURE").is_none() {
            return;
        }
        let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut Vec::new());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn native_process_rows_count_an_ffmpeg_named_child() {
        // A copied /bin/sleep is killed at launch (platform binaries carry launch
        // constraints), so this ad-hoc signed test binary runs its fixture under the
        // bundled binary's file name instead.
        let (ffmpeg, scratch_dir) = this_program_named("ffmpeg");
        let fixture = OwnedTestChild {
            child: Command::new(&ffmpeg)
                .args([
                    "--exact",
                    "diagnostics::tests::ffmpeg_named_child_fixture",
                    "--ignored",
                ])
                .env("VIDEORC_FFMPEG_NAMED_CHILD_FIXTURE", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn the ffmpeg-named fixture"),
            _scratch_dir: Some(scratch_dir),
        };
        let own_pid = std::process::id();
        let fixture_pid = fixture.child.id();

        let rows = native_rows_once_named(fixture_pid, "ffmpeg");

        let row = rows
            .iter()
            .find(|row| row.pid == fixture_pid)
            .expect("the fixture is sampled");
        assert_eq!(row.parent_pid, own_pid);
        assert_eq!(executable_file_name(&row.command), Some("ffmpeg"));
        // Other tests in this binary may run real FFmpeg children at the same time, so
        // the exact count aggregates only this test's own row and its fixture.
        let ours = rows
            .into_iter()
            .filter(|row| row.pid == own_pid || row.pid == fixture_pid)
            .collect::<Vec<_>>();
        let snapshot = runtime_resource_snapshot_from_rows(&ours, own_pid);
        assert_eq!(snapshot.active_ffmpeg_processes, 1);
        assert_eq!(snapshot.active_ffprobe_processes, 0);
        assert!(snapshot.backend_rss_bytes.is_some_and(|bytes| bytes > 0));
        // The sampler's own collection counts it too, beside any concurrent ones.
        assert!(collect_runtime_resource_snapshot().active_ffmpeg_processes >= 1);
    }

    /// Windows has no `ps`: before Toolhelp every sample read zero FFmpeg processes
    /// and no memory. This test binary runs its fixture as `ffmpeg.exe`, the bundled
    /// binary's file name.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_process_rows_read_own_working_set_and_count_an_ffmpeg_exe_child() {
        fn windows_build() -> u32 {
            let mut version = windows::Win32::System::SystemInformation::OSVERSIONINFOW::default();
            version.dwOSVersionInfoSize = size_of_val(&version) as u32;
            // SAFETY: a live local of the size it names.
            let status =
                unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
            assert!(status.is_ok());
            version.dwBuildNumber
        }

        let scratch_dir = ScratchDir(
            std::env::temp_dir().join(format!("videorc-windows-sampler-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&scratch_dir.0).unwrap();
        let ffmpeg = scratch_dir.0.join("ffmpeg.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &ffmpeg).unwrap();
        let fixture = OwnedTestChild {
            child: Command::new(&ffmpeg)
                .args([
                    "--exact",
                    "diagnostics::tests::ffmpeg_named_child_fixture",
                    "--ignored",
                ])
                .env("VIDEORC_FFMPEG_NAMED_CHILD_FIXTURE", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn the ffmpeg.exe fixture"),
            _scratch_dir: Some(scratch_dir),
        };
        let own_pid = std::process::id();
        let fixture_pid = fixture.child.id();

        // CreateProcess has returned, so the child is already in the process list.
        let rows = collect_windows_process_rows().expect("this process is sampled");

        // The light list, where this Windows has it, names both processes as
        // Toolhelp does.
        let toolhelp = list_windows_processes_toolhelp().expect("Toolhelp lists processes");
        let basic = list_windows_processes_basic();
        // 24H2 got the list in an update; every later Windows has it.
        assert!(
            basic.is_some() || windows_build() <= 26_100,
            "this Windows has the light list"
        );
        for listed in basic.iter().chain([&toolhelp]) {
            let entry = |pid| {
                let found = listed.iter().find(|(listed, ..)| *listed == pid);
                found.cloned().expect("listed")
            };
            assert_eq!(
                entry(fixture_pid),
                (fixture_pid, own_pid, "ffmpeg.exe".into())
            );
            assert_eq!(
                Some(&entry(own_pid)),
                toolhelp.iter().find(|(pid, ..)| *pid == own_pid)
            );
        }

        let own = rows.iter().find(|row| row.pid == own_pid).expect("own row");
        assert!(own.rss_kib > 0, "own working set is sampled");
        let row = rows
            .iter()
            .find(|row| row.pid == fixture_pid)
            .expect("the fixture is sampled");
        assert_eq!(row.parent_pid, own_pid);
        assert_eq!(row.command, "ffmpeg.exe");
        // Other tests in this binary may run real FFmpeg children at the same time, so
        // the exact count aggregates only this test's own row and its fixture.
        let ours = rows
            .into_iter()
            .filter(|row| row.pid == own_pid || row.pid == fixture_pid)
            .collect::<Vec<_>>();
        let snapshot = runtime_resource_snapshot_from_rows(&ours, own_pid);
        assert_eq!(snapshot.active_ffmpeg_processes, 1);
        assert_eq!(snapshot.active_ffprobe_processes, 0);
        assert!(snapshot.backend_rss_bytes.is_some_and(|bytes| bytes > 0));
        let sampled = collect_runtime_resource_snapshot();
        assert!(sampled.active_ffmpeg_processes >= 1);
        assert!(sampled.backend_rss_bytes.is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn stream_health_updates_stats_and_classifies_encoder_lag() {
        let stats = apply_stream_health(
            idle_diagnostics(),
            &StreamHealth {
                session_id: "session".to_string(),
                fps: Some(29.7),
                dropped_frames: Some(4),
                speed: Some(0.82),
                bitrate_kbps: Some(5_900.0),
                total_bytes: Some(1_024),
                duplicated_frames: Some(2),
                created_at: "now".to_string(),
            },
            30,
        );

        assert_eq!(stats.session_id.as_deref(), Some("session"));
        assert_eq!(stats.capture_fps, None);
        assert_eq!(stats.render_fps, None);
        assert_eq!(stats.dropped_frames, 4);
        assert_eq!(stats.skipped_frames, 4);
        assert_eq!(stats.stream_measured_bitrate_kbps, Some(5_900.0));
        assert_eq!(stats.stream_measured_bitrate_min_kbps, Some(5_900.0));
        assert_eq!(stats.stream_measured_bitrate_max_kbps, Some(5_900.0));
        assert_eq!(stats.stream_output_total_bytes, 1_024);
        assert_eq!(stats.stream_duplicated_frames, 2);
        assert_eq!(stats.bottleneck, DiagnosticBottleneck::Encoder);
    }

    #[test]
    fn stream_health_never_publishes_non_finite_encoder_speed() {
        for speed in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.5] {
            let stats = apply_stream_health(
                idle_diagnostics(),
                &StreamHealth {
                    session_id: "session".to_string(),
                    fps: None,
                    dropped_frames: None,
                    speed: Some(speed),
                    bitrate_kbps: None,
                    total_bytes: None,
                    duplicated_frames: None,
                    created_at: "now".to_string(),
                },
                30,
            );
            assert_eq!(stats.encoder_speed, None);
        }
    }

    // Plan 218 S2: FFmpeg's progress describes its first output. With a
    // recording that is the recording file, and it must never pose as the
    // stream; the stream's own encoder fills the stream fields.
    #[test]
    fn ffmpeg_progress_for_the_recording_file_fills_the_recording_fields() {
        let health = StreamHealth {
            session_id: "session-a".to_string(),
            fps: Some(30.0),
            dropped_frames: Some(0),
            speed: Some(1.0),
            bitrate_kbps: Some(8_166.0),
            total_bytes: Some(50_000),
            duplicated_frames: Some(0),
            created_at: "first".to_string(),
        };
        let stats = apply_stream_health_from(
            idle_diagnostics(),
            &health,
            30,
            FfmpegProgressOutput::Recording,
        );
        assert_eq!(stats.recording_measured_bitrate_kbps, Some(8_166.0));
        assert_eq!(stats.recording_output_total_bytes, 50_000);
        assert_eq!(stats.stream_measured_bitrate_kbps, None);
        assert_eq!(stats.stream_output_total_bytes, 0);

        let bridge = EncoderBridgeDiagnosticSnapshot {
            stream_measured_bitrate_kbps: Some(5_900.0),
            stream_output_total_bytes: Some(40_000),
            stream_video_toolbox_fifo_write_p95_ms: Some(79.8),
            stream_queue_age_p95_ms: Some(133.0),
            stream_queue_depth_trips: Some(2),
            stream_queue_age_trips: Some(300),
            stream_queue_last_trip: Some("age".to_string()),
            stream_delivery: Some(crate::protocol::StreamDeliveryState {
                target_fps: 30,
                delivered_fps: 21.0,
                drop_percent: 30.0,
                window_seconds: 30.0,
                degraded: true,
                degraded_since: Some("t".to_string()),
                bitrate_kbps: Some(4_800),
                chosen_bitrate_kbps: Some(6_000),
                at_floor: false,
                uplink_overflows: 1,
            }),
            ..Default::default()
        };
        let stats = apply_encoder_bridge_stats(stats, bridge, 30);
        assert_eq!(stats.stream_measured_bitrate_kbps, Some(5_900.0));
        assert_eq!(stats.stream_measured_bitrate_min_kbps, Some(5_900.0));
        assert_eq!(stats.stream_output_total_bytes, 40_000);
        assert_eq!(
            stats.encoder_bridge_stream_video_toolbox_fifo_write_p95_ms,
            Some(79.8)
        );
        assert_eq!(stats.encoder_bridge_stream_queue_age_p95_ms, Some(133.0));
        assert_eq!(stats.encoder_bridge_stream_queue_depth_trips, 2);
        assert_eq!(stats.encoder_bridge_stream_queue_age_trips, 300);
        assert_eq!(
            stats.encoder_bridge_stream_queue_last_trip.as_deref(),
            Some("age")
        );
        assert!(stats.stream_delivery.as_ref().is_some_and(|d| d.degraded));

        // A recording-role emission carries none of it and erases nothing.
        let quiet = EncoderBridgeDiagnosticSnapshot {
            stream_measured_bitrate_kbps: Some(4_100.0),
            ..Default::default()
        };
        let stats = apply_encoder_bridge_stats(stats, quiet, 30);
        assert_eq!(stats.stream_measured_bitrate_min_kbps, Some(4_100.0));
        assert_eq!(stats.stream_measured_bitrate_max_kbps, Some(5_900.0));
        assert_eq!(stats.stream_output_total_bytes, 40_000);
        assert_eq!(stats.encoder_bridge_stream_queue_age_trips, 300);
        assert!(stats.stream_delivery.is_some());
    }

    #[test]
    fn stream_health_tracks_bitrate_range_and_resets_session_counters() {
        let first = apply_stream_health(
            idle_diagnostics(),
            &StreamHealth {
                session_id: "session-a".to_string(),
                fps: Some(60.0),
                dropped_frames: Some(0),
                speed: Some(1.0),
                bitrate_kbps: Some(12_100.0),
                total_bytes: Some(10_000),
                duplicated_frames: Some(3),
                created_at: "first".to_string(),
            },
            60,
        );
        let same_session = apply_stream_health(
            first,
            &StreamHealth {
                session_id: "session-a".to_string(),
                fps: None,
                dropped_frames: None,
                speed: None,
                bitrate_kbps: Some(11_900.0),
                total_bytes: Some(9_000),
                duplicated_frames: Some(1),
                created_at: "second".to_string(),
            },
            60,
        );
        assert_eq!(
            same_session.stream_measured_bitrate_min_kbps,
            Some(11_900.0)
        );
        assert_eq!(
            same_session.stream_measured_bitrate_max_kbps,
            Some(12_100.0)
        );
        assert_eq!(same_session.stream_output_total_bytes, 10_000);
        assert_eq!(same_session.stream_duplicated_frames, 3);

        let new_session = apply_stream_health(
            same_session,
            &StreamHealth {
                session_id: "session-b".to_string(),
                fps: None,
                dropped_frames: None,
                speed: None,
                bitrate_kbps: Some(0.0),
                total_bytes: Some(25),
                duplicated_frames: Some(0),
                created_at: "third".to_string(),
            },
            60,
        );
        assert_eq!(new_session.stream_measured_bitrate_kbps, Some(0.0));
        assert_eq!(new_session.stream_measured_bitrate_min_kbps, None);
        assert_eq!(new_session.stream_measured_bitrate_max_kbps, None);
        assert_eq!(new_session.stream_output_total_bytes, 25);
        assert_eq!(new_session.stream_duplicated_frames, 0);
    }

    #[test]
    fn audio_drops_take_priority_over_video_stats() {
        let stats = apply_audio_stats(idle_diagnostics(), 48_000, 128, None, None);

        assert_eq!(stats.mic_captured_frames, Some(48_000));
        assert_eq!(stats.mic_dropped_frames, 128);
        assert_eq!(stats.bottleneck, DiagnosticBottleneck::Audio);
    }

    #[test]
    fn low_audio_capture_coverage_is_an_audio_bottleneck_even_without_drops() {
        let healthy = apply_audio_stats(idle_diagnostics(), 48_000, 0, Some(1.0), Some(0.5));
        assert!(healthy.mic_live_level.is_some_and(|level| level > 0.0));
        assert!(healthy.mic_live_peak_db.is_some());
        let stopped = apply_audio_stats(healthy.clone(), 48_000, 0, None, None);
        assert!(stopped.mic_live_level.is_none(), "stop clears the meter");
        assert_eq!(healthy.mic_capture_coverage, Some(1.0));
        assert_ne!(healthy.bottleneck, DiagnosticBottleneck::Audio);

        let gap = apply_audio_stats(idle_diagnostics(), 24_000, 0, Some(0.5), None);
        assert_eq!(gap.mic_capture_coverage, Some(0.5));
        assert_eq!(gap.bottleneck, DiagnosticBottleneck::Audio);
    }

    #[test]
    fn system_audio_stats_meter_only_while_attached_and_omit_without_a_bus() {
        let mut system = crate::session_audio::SystemAudioObservation {
            attached: true,
            device_name: Some("System audio".into()),
            cutover_sample: Some(4_800),
            live_peak: 0.5,
            session_peak: 0.7,
            captured_frames: 96_000,
            generated_frames: 480,
            dropped_frames: 0,
            mix_clipped_samples: 12,
        };
        let live = apply_system_audio_stats(idle_diagnostics(), Some(&system));
        assert_eq!(live.system_audio_active, Some(true));
        assert!(
            live.system_audio_live_level
                .is_some_and(|level| level > 0.0)
        );
        assert!(
            live.system_audio_live_peak_db
                .is_some_and(|peak| (peak + 6.02).abs() < 0.01)
        );
        assert_eq!(live.system_audio_captured_frames, Some(96_000));
        assert_eq!(live.audio_mix_clipped_samples, Some(12));
        system.attached = false;
        let off = apply_system_audio_stats(live, Some(&system));
        assert_eq!(off.system_audio_active, Some(false));
        assert_eq!(off.system_audio_live_level, None);
        assert_eq!(off.system_audio_live_peak_db, None);
        let none = apply_system_audio_stats(off, None);
        let json = serde_json::to_value(&none).unwrap();
        for key in [
            "systemAudioLiveLevel",
            "systemAudioLivePeakDb",
            "systemAudioCapturedFrames",
            "systemAudioActive",
            "audioMixClippedSamples",
        ] {
            assert!(json.get(key).is_none(), "{key} is omitted, never null");
        }
    }

    #[test]
    fn recording_risk_is_off_when_idle_and_on_for_real_problems() {
        // Idle: never at risk.
        let (idle, reasons) = classify_recording_risk(&idle_diagnostics());
        assert!(!idle);
        assert!(reasons.is_empty());

        // Active record, clean: not at risk.
        let mut clean = starting_diagnostics("s", 30, "record");
        clean.encoder_speed = Some(1.0);
        let (risk, reasons) = classify_recording_risk(&clean);
        assert!(!risk, "clean run flagged: {reasons:?}");

        // Duplicate frames re-fed to the encoder → at risk.
        let mut compromised = starting_diagnostics("s", 30, "record");
        compromised.encoder_speed = Some(1.0);
        compromised.encoder_bridge_repeated_frames = 5;
        let (risk, reasons) = classify_recording_risk(&compromised);
        assert!(risk);
        assert!(reasons.iter().any(|reason| reason.contains("duplicate")));

        let mut queue_drops = starting_diagnostics("s", 30, "record");
        queue_drops.encoder_bridge_recording_queue_dropped_frames = 3;
        let (risk, reasons) = classify_recording_risk(&queue_drops);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("recording output queue dropped 3"))
        );

        // Microphone capture gap → at risk.
        let mut gappy = starting_diagnostics("s", 30, "record");
        gappy.encoder_speed = Some(1.0);
        gappy.mic_capture_coverage = Some(0.5);
        let (risk, reasons) = classify_recording_risk(&gappy);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("microphone capture gap"))
        );
    }

    #[test]
    fn recording_risk_flags_a_starved_second_leg_by_frames_not_bitrate() {
        let mut stats = starting_diagnostics("s", 30, "record+stream");
        stats.encoder_speed = Some(1.0);
        stats.encoder_bridge_active_encoded_output_encoders = 2;
        stats.stream_output_width = Some(1080);
        stats.stream_output_height = Some(1920);
        // The 2026-09-21 live session: a sixth of the bytes, every frame.
        stats.encoder_bridge_recording_encoded_output_frames = 48_329;
        stats.encoder_bridge_recording_encoded_output_bytes = 1_204_683_884;
        stats.encoder_bridge_stream_encoded_output_frames = 48_325;
        stats.encoder_bridge_stream_encoded_output_bytes = 218_636_672;
        let (risk, reasons) = classify_recording_risk(&stats);
        assert!(
            !risk,
            "a low-bitrate but fully fed leg is healthy: {reasons:?}"
        );

        stats.encoder_bridge_stream_encoded_output_frames = 30_000;
        let (risk, reasons) = classify_recording_risk(&stats);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("second encoded leg (1080x1920) is starved")),
            "{reasons:?}"
        );

        // Startup skew is never starvation, and a single-encode session has
        // no second leg to judge.
        stats.encoder_bridge_recording_encoded_output_frames = 120;
        stats.encoder_bridge_stream_encoded_output_frames = 10;
        assert!(!classify_recording_risk(&stats).0);
        stats.encoder_bridge_recording_encoded_output_frames = 48_329;
        stats.encoder_bridge_active_encoded_output_encoders = 1;
        assert!(!classify_recording_risk(&stats).0);
    }

    #[test]
    fn recording_risk_flags_sustained_freshness_stalls() {
        let mut healthy = starting_diagnostics("s", 30, "record");
        healthy.encoder_speed = Some(1.0);
        healthy.encoder_bridge_source_age_ms = Some(100);
        healthy.encoder_bridge_source_age_p95_ms = Some(100.0);
        healthy.compositor_tick_gap_p95_ms = Some(100.0);
        healthy.compositor_tick_gap_max_ms = Some(100.0);
        healthy.encoder_bridge_deadline_lag_p95_ms = Some(100.0);
        healthy.encoder_bridge_deadline_lag_max_ms = Some(100.0);

        let (risk, reasons) = classify_recording_risk(&healthy);
        assert!(!risk, "budget-bound run flagged: {reasons:?}");

        let mut stale_source = healthy.clone();
        stale_source.encoder_bridge_source_age_p95_ms = Some(141.0);
        let (risk, reasons) = classify_recording_risk(&stale_source);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("encoder source freshness"))
        );

        let mut stalled_compositor = healthy.clone();
        stalled_compositor.compositor_tick_gap_max_ms = Some(186.0);
        let (risk, reasons) = classify_recording_risk(&stalled_compositor);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("compositor tick cadence"))
        );

        let mut late_writer = healthy.clone();
        late_writer.encoder_bridge_deadline_lag_max_ms = Some(132.0);
        let (risk, reasons) = classify_recording_risk(&late_writer);
        assert!(risk);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("encoder writer deadline"))
        );

        let mut idle = idle_diagnostics();
        idle.encoder_bridge_source_age_p95_ms = Some(250.0);
        idle.compositor_tick_gap_max_ms = Some(250.0);
        idle.encoder_bridge_deadline_lag_max_ms = Some(250.0);
        let (risk, reasons) = classify_recording_risk(&idle);
        assert!(!risk, "idle diagnostics flagged: {reasons:?}");
    }

    #[test]
    fn recording_risk_flags_incident_low_video_cadence() {
        let mut incident = starting_diagnostics("live", 30, "record+stream");
        incident.capture_fps = Some(8.88);
        incident.render_fps = Some(8.88);
        incident.encoder_bridge_input_fps = Some(8.88);
        incident.encoder_bridge_writer_loop_p95_ms = Some(662.57);
        incident.encoder_bridge_writer_active_p95_ms = Some(628.24);
        incident.encoder_bridge_compositor_wait_p95_ms = Some(0.0018);
        incident.encoder_bridge_video_toolbox_submit_p95_ms = Some(0.0907);
        incident.encoder_bridge_video_toolbox_fifo_write_p95_ms = Some(0.449);
        incident.encoder_bridge_deadline_lag_p95_ms = Some(6.10);
        incident.encoder_bridge_deadline_lag_max_ms = Some(6.10);
        incident.encoder_bridge_late_deadline_ticks = 1;
        incident.encoder_bridge_recording_video_toolbox_output_frames = 493;
        incident.encoder_bridge_stream_video_toolbox_output_frames = 1704;
        incident.encoder_bridge_separate_output_encoders_active = true;
        incident.mic_dropped_frames = 0;
        incident.mic_capture_coverage = Some(1.0);

        let (risk, reasons) = classify_recording_risk(&incident);
        assert!(risk, "incident diagnostics were not flagged: {reasons:?}");
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("video cadence")),
            "risk reasons did not explain the cadence collapse: {reasons:?}"
        );
    }

    #[test]
    fn startup_barrier_stats_are_recorded_in_diagnostics() {
        let stats = apply_recording_startup_barrier_stats(
            starting_diagnostics("s", 30, "record"),
            RecordingStartupBarrierDiagnosticSnapshot {
                state: "ready".to_string(),
                wait_ms: 42,
                timeout_reason: None,
                first_source_frame_ms: Some(10),
                first_full_resolution_compositor_frame_ms: Some(20),
                first_encoded_frame_ms: Some(43),
            },
        );

        assert_eq!(
            stats.recording_startup_barrier_state.as_deref(),
            Some("ready")
        );
        assert_eq!(stats.recording_startup_barrier_wait_ms, Some(42));
        assert_eq!(stats.recording_startup_barrier_timeout_reason, None);
        assert_eq!(stats.first_source_frame_ms, Some(10));
        assert_eq!(stats.first_full_resolution_compositor_frame_ms, Some(20));
        assert_eq!(stats.first_encoded_frame_ms, Some(43));
    }

    #[test]
    fn record_timelines_are_recorded_in_diagnostics_by_kind() {
        let start = RecordingTimelineSnapshot {
            kind: "start".to_string(),
            session_id: Some("s".to_string()),
            cold: Some(true),
            requested_at_epoch_ms: None,
            click_to_origin_ms: Some(12),
            total_ms: 400,
            outcome: "running".to_string(),
            marks: vec![RecordingTimelineMark {
                phase: "running".to_string(),
                at_ms: 400,
            }],
        };
        let stop = RecordingTimelineSnapshot {
            kind: "stop".to_string(),
            total_ms: 90,
            outcome: "idle".to_string(),
            ..start.clone()
        };
        let unknown = RecordingTimelineSnapshot {
            kind: "mystery".to_string(),
            ..start.clone()
        };

        let stats = apply_recording_timeline_stats(starting_diagnostics("s", 30, "record"), start);
        let stats = apply_recording_timeline_stats(stats, stop);
        let stats = apply_recording_timeline_stats(stats, unknown);

        assert_eq!(
            stats.recording_start_timeline.as_ref().unwrap().total_ms,
            400
        );
        assert_eq!(
            stats.recording_start_timeline.as_ref().unwrap().cold,
            Some(true)
        );
        assert_eq!(stats.recording_stop_timeline.as_ref().unwrap().total_ms, 90);
        assert_eq!(
            stats.recording_stop_timeline.as_ref().unwrap().outcome,
            "idle"
        );
    }

    #[test]
    fn permission_logs_map_to_specific_panes() {
        assert_eq!(
            permission_pane_for_log("screen-capture-fallback", "permission denied"),
            Some(PermissionPane::ScreenRecording)
        );
        assert_eq!(
            permission_pane_for_log("camera-source-unavailable", "camera permission denied"),
            Some(PermissionPane::Camera)
        );
        assert_eq!(
            permission_pane_for_log("audio-device", "microphone permission denied"),
            Some(PermissionPane::Microphone)
        );
    }

    #[test]
    fn idle_diagnostics_include_resource_and_preview_source_defaults() {
        let stats = idle_diagnostics();

        assert_eq!(stats.active_output_mode, None);
        assert_eq!(stats.active_scene_revision, None);
        assert_eq!(stats.encoder_bridge_queue_depth, 0);
        assert_eq!(stats.encoder_bridge_input_fps, None);
        assert_eq!(stats.encoder_bridge_dropped_frames, 0);
        assert_eq!(stats.encoder_bridge_raw_video_copied_frames, 0);
        assert_eq!(stats.encoder_bridge_metal_target_copied_frames, 0);
        assert_eq!(stats.encoder_bridge_metal_target_handle_frames, 0);
        assert_eq!(stats.encoder_bridge_zero_copy_frames, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_probe_frames, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_probe_bytes, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_probe_errors, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_output_frames, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_output_bytes, 0);
        assert_eq!(stats.encoder_bridge_video_toolbox_output_encode_ms, None);
        assert_eq!(stats.encoder_bridge_error, None);
        assert_eq!(stats.compositor_backend, None);
        assert_eq!(stats.compositor_fallback_reason, None);
        assert_eq!(stats.compositor_cpu_fallback_frames, 0);
        assert_eq!(stats.compositor_source_iosurface_import_frames, 0);
        assert_eq!(stats.compositor_source_cvpixelbuffer_import_frames, 0);
        assert_eq!(stats.compositor_source_byte_upload_frames, 0);
        assert_eq!(stats.compositor_source_import_failures, 0);
        assert_eq!(stats.compositor_camera_source_iosurface_import_frames, 0);
        assert_eq!(
            stats.compositor_camera_source_cvpixelbuffer_import_frames,
            0
        );
        assert_eq!(stats.compositor_camera_source_byte_upload_frames, 0);
        assert_eq!(stats.compositor_camera_source_import_failures, 0);
        assert_eq!(stats.compositor_screen_source_iosurface_import_frames, 0);
        assert_eq!(
            stats.compositor_screen_source_cvpixelbuffer_import_frames,
            0
        );
        assert_eq!(stats.compositor_screen_source_byte_upload_frames, 0);
        assert_eq!(stats.compositor_screen_source_import_failures, 0);
        assert_eq!(stats.compositor_source_import_p95_ms, None);
        assert_eq!(stats.capture_recovery_phase, None);
        assert_eq!(stats.capture_recovery_source, None);
        assert_eq!(stats.capture_recovery_attempts, None);
        assert_eq!(stats.capture_recovery_last_error, None);
        assert_eq!(stats.capture_recovery_last_duration_ms, None);
        assert_eq!(stats.preview_compositor_frame_lag, None);
        assert!(!stats.preview_frame_polling_suppressed);
        assert!(!stats.preview_source_pixels_present);
        assert_eq!(stats.preview_camera_frame_age_ms, None);
        assert_eq!(stats.preview_camera_source_fps, None);
        assert_eq!(stats.preview_camera_dropped_frames, 0);
        assert_eq!(stats.preview_camera_state, None);
        assert_eq!(stats.preview_camera_device_unique_id, None);
        assert_eq!(stats.preview_camera_status_message, None);
        assert_eq!(stats.preview_camera_requested_width, None);
        assert_eq!(stats.preview_camera_requested_height, None);
        assert_eq!(stats.preview_camera_actual_width, None);
        assert_eq!(stats.preview_camera_actual_height, None);
        assert_eq!(stats.preview_camera_selected_format_width, None);
        assert_eq!(stats.preview_camera_selected_format_height, None);
        assert_eq!(stats.preview_camera_selected_format_min_fps, None);
        assert_eq!(stats.preview_camera_selected_format_max_fps, None);
        assert_eq!(stats.preview_camera_capability_device_id, None);
        assert!(stats.preview_camera_capability_formats.is_empty());
        assert_eq!(stats.preview_camera_capability_error, None);
        assert_eq!(stats.preview_screen_frame_age_ms, None);
        assert_eq!(stats.preview_screen_source_fps, None);
        assert_eq!(stats.preview_screen_dropped_frames, 0);
        assert_eq!(stats.preview_screen_native_width, None);
        assert_eq!(stats.preview_screen_native_height, None);
        assert_eq!(stats.preview_screen_requested_width, None);
        assert_eq!(stats.preview_screen_requested_height, None);
        assert_eq!(stats.preview_screen_actual_width, None);
        assert_eq!(stats.preview_screen_actual_height, None);
        assert_eq!(stats.preview_screen_iosurface_available, None);
        assert_eq!(stats.preview_screen_d3d11_texture_available, None);
        assert_eq!(stats.preview_screen_capture_gap_p95_ms, None);
        assert_eq!(stats.preview_screen_capture_gap_max_ms, None);
        assert_eq!(stats.preview_screen_pixel_buffer_lock_p95_ms, None);
        assert_eq!(stats.preview_screen_row_copy_p95_ms, None);
        assert_eq!(stats.preview_screen_publish_p95_ms, None);
        assert_eq!(stats.preview_screen_frame_bytes, 0);
        assert_eq!(stats.preview_screen_capture_queue_depth, 0);
        assert_eq!(stats.preview_source_frame_buffer_count, 0);
        assert_eq!(stats.preview_source_frame_bytes, 0);
        assert_eq!(stats.preview_source_frame_dropped_frames, 0);
        assert_eq!(stats.backend_rss_bytes, None);
        assert_eq!(stats.active_ffmpeg_processes, 0);
        assert_eq!(stats.active_ffprobe_processes, 0);
        assert!(stats.duplicate_capture_sources.is_empty());
        assert!(stats.source_registry.entries.is_empty());
    }

    #[test]
    fn capture_recovery_diagnostics_omit_idle_and_sanitize_non_finite_duration() {
        let idle = CaptureRecoveryStatus {
            revision: 1,
            phase: CaptureRecoveryPhase::Idle,
            retryable: false,
            attempts: 0,
            stage: None,
            source: None,
            trigger: None,
            source_generation: None,
            detected_at: None,
            updated_at: None,
            message: None,
            last_error: None,
            last_duration_ms: Some(f64::NAN),
        };
        let stats = apply_capture_recovery_status(idle_diagnostics(), &idle);
        let wire = serde_json::to_value(stats).expect("idle recovery diagnostics serialize");
        for field in [
            "captureRecoveryPhase",
            "captureRecoverySource",
            "captureRecoveryAttempts",
            "captureRecoveryLastError",
            "captureRecoveryLastDurationMs",
        ] {
            assert!(
                wire.get(field).is_none(),
                "idle recovery field {field} must be omitted"
            );
        }

        let failed = CaptureRecoveryStatus {
            revision: 2,
            phase: CaptureRecoveryPhase::Failed,
            retryable: true,
            attempts: 1,
            stage: Some(crate::protocol::CaptureRecoveryStage::CameraDelivery),
            source: Some(crate::protocol::CaptureRecoverySource::Camera),
            trigger: Some(crate::protocol::CaptureRecoveryTrigger::Automatic),
            source_generation: Some(8),
            detected_at: Some("2026-08-28T10:00:00Z".to_string()),
            updated_at: Some("2026-08-28T10:00:03Z".to_string()),
            message: Some("Restart did not restore cadence.".to_string()),
            last_error: Some("cadence remained below threshold".to_string()),
            last_duration_ms: Some(f64::INFINITY),
        };
        let stats = apply_capture_recovery_status(idle_diagnostics(), &failed);
        let wire = serde_json::to_value(stats).expect("failed recovery diagnostics serialize");
        assert_eq!(wire["captureRecoveryPhase"], "failed");
        assert_eq!(wire["captureRecoverySource"], "camera");
        assert_eq!(wire["captureRecoveryAttempts"], 1);
        assert_eq!(
            wire["captureRecoveryLastError"],
            "cadence remained below threshold"
        );
        assert!(
            wire.get("captureRecoveryLastDurationMs").is_none(),
            "non-finite recovery duration must be omitted, never serialized as null"
        );

        let failed_screen = CaptureRecoveryStatus {
            stage: Some(crate::protocol::CaptureRecoveryStage::ScreenDelivery),
            source: Some(crate::protocol::CaptureRecoverySource::Screen),
            ..failed
        };
        let wire = serde_json::to_value(apply_capture_recovery_status(
            idle_diagnostics(),
            &failed_screen,
        ))
        .expect("screen recovery diagnostics serialize");
        assert_eq!(wire["captureRecoverySource"], "screen");
    }

    #[test]
    fn diagnostics_track_active_output_mode_and_scene_revision() {
        let stats = starting_diagnostics("session", 30, "record+stream");

        assert_eq!(stats.session_id.as_deref(), Some("session"));
        assert_eq!(stats.active_output_mode.as_deref(), Some("record+stream"));
        assert_eq!(stats.active_scene_revision, None);

        let stats = apply_active_scene_revision(stats, Some(42));

        assert_eq!(stats.active_output_mode.as_deref(), Some("record+stream"));
        assert_eq!(stats.active_scene_revision, Some(42));
    }

    #[test]
    fn compositor_stats_record_backend_and_fallback_reason() {
        let stats = apply_compositor_stats(
            idle_diagnostics(),
            30,
            PreviewTransport::ElectronProofSurface,
            PreviewSurfaceBacking::ElectronBrowserWindow,
            CompositorBackend::CpuFallback,
            Some("VIDEORC_METAL_COMPOSITOR disabled".to_string()),
            CompositorCpuFrameCounts {
                cpu: 0,
                fallback: 12,
            },
            29.9,
            17,
            0,
            0.0,
            0,
            4.0,
            8.0,
            12.0,
        );

        assert_eq!(
            stats.compositor_backend,
            Some(CompositorBackend::CpuFallback)
        );
        assert_eq!(
            stats.compositor_fallback_reason.as_deref(),
            Some("VIDEORC_METAL_COMPOSITOR disabled")
        );
        assert_eq!(stats.compositor_cpu_fallback_frames, 12);
        assert_eq!(stats.compositor_cpu_frames, 0);
        assert_eq!(
            stats.preview_surface_backing,
            PreviewSurfaceBacking::ElectronBrowserWindow
        );
    }

    #[test]
    fn compositor_cpu_frame_counts_split_expected_cpu_from_fallback() {
        // Windows has no GPU compositor: its CPU frames are the expected path
        // and must never land in the fallback (fault) bucket. GPU frames
        // count nowhere.
        let mut counts = CompositorCpuFrameCounts::default();
        counts.record(CompositorBackend::Cpu);
        counts.record(CompositorBackend::Cpu);
        counts.record(CompositorBackend::CpuFallback);
        counts.record(CompositorBackend::Metal);
        counts.record(CompositorBackend::D3d11);
        counts.record(CompositorBackend::Gles);
        assert_eq!(
            counts,
            CompositorCpuFrameCounts {
                cpu: 2,
                fallback: 1
            }
        );

        let stats = apply_compositor_stats(
            idle_diagnostics(),
            60,
            PreviewTransport::Unavailable,
            PreviewSurfaceBacking::None,
            CompositorBackend::Cpu,
            None,
            counts,
            59.5,
            17,
            0,
            0.0,
            0,
            4.0,
            8.0,
            12.0,
        );
        assert_eq!(stats.compositor_cpu_frames, 2);
        assert_eq!(stats.compositor_cpu_fallback_frames, 1);
    }

    #[test]
    fn windows_d3d11_media_session_end_resets_only_the_ended_session() {
        let mut stats = starting_diagnostics("session-a", 60, "record");
        stats.windows_d3d11_media.state = crate::protocol::WindowsD3d11MediaState::Draining;
        stats.windows_d3d11_media.fallback_reason = Some("encoder stalled".to_string());
        stats.windows_d3d11_media.generation = Some(7);
        stats.windows_d3d11_media.texture_import_frames = 120;

        // A different session's snapshot is not ours to clear.
        let untouched = apply_windows_d3d11_media_session_end(stats.clone(), "session-b");
        assert_eq!(
            untouched.windows_d3d11_media.state,
            crate::protocol::WindowsD3d11MediaState::Draining
        );
        assert_eq!(untouched.windows_d3d11_media.generation, Some(7));

        let ended = apply_windows_d3d11_media_session_end(stats, "session-a");
        assert_eq!(
            ended.windows_d3d11_media.state,
            crate::protocol::WindowsD3d11MediaState::Unavailable
        );
        assert_eq!(ended.windows_d3d11_media.fallback_reason, None);
        assert_eq!(ended.windows_d3d11_media.generation, None);
        // Session counters stay readable after stop; only the live identity goes.
        assert_eq!(ended.windows_d3d11_media.texture_import_frames, 120);
    }

    #[test]
    fn recording_frame_accounting_counters_reset_and_snapshot() {
        let accounting = RecordingFrameAccounting::new();
        accounting.record_compositor_tick(0);
        accounting.record_compositor_tick(2);
        accounting.record_bridge_input(BridgeInputKind::Fresh);
        accounting.record_bridge_input(BridgeInputKind::Repeated);
        accounting.record_bridge_input(BridgeInputKind::Repeated);
        accounting.record_bridge_input(BridgeInputKind::Synthetic);
        accounting.record_mf_submitted_frame();
        accounting.record_mf_input_credit_timeout();
        for wait_ms in [1.0, 2.0, 3.0, 4.0, 50.0] {
            accounting.record_mf_input_credit_wait(Duration::from_secs_f64(wait_ms / 1000.0));
        }
        let snapshot = accounting.snapshot();
        assert_eq!(snapshot.compositor_ticks, 2);
        assert_eq!(snapshot.compositor_tick_skipped, 2);
        assert_eq!(snapshot.bridge_fresh_frames, 1);
        assert_eq!(snapshot.bridge_repeated_frames, 2);
        assert_eq!(snapshot.bridge_synthetic_frames, 1);
        assert_eq!(snapshot.mf_submitted_frames, 1);
        assert_eq!(snapshot.mf_input_credit_timeouts, 1);
        assert_eq!(snapshot.mf_input_credit_wait_p95_ms, Some(50.0));

        accounting.reset();
        assert_eq!(
            accounting.snapshot(),
            RecordingFrameAccountingSnapshot::default()
        );

        // The wait window stays bounded under a long session.
        for _ in 0..(MF_INPUT_CREDIT_WAIT_SAMPLE_LIMIT * 2) {
            accounting.record_mf_input_credit_wait(Duration::from_millis(1));
        }
        assert_eq!(
            accounting.mf_input_credit_wait_ms.lock().unwrap().len(),
            MF_INPUT_CREDIT_WAIT_SAMPLE_LIMIT
        );
    }

    #[test]
    fn recording_frame_accounting_message_names_every_stage() {
        let mut stats = starting_diagnostics("session-a", 60, "record");
        stats.preview_screen_source_fps = Some(59.0);
        stats.preview_camera_source_fps = None;
        stats.render_fps = Some(32.0);
        stats.encoder_bridge_input_fps = Some(17.7);
        stats.encoder_bridge_repeated_frames = 3;
        stats.encoder_bridge_synthetic_frames = 0;
        stats.encoder_bridge_zero_copy_frames = 119;
        stats.encoder_bridge_output_queue_dropped_frames = 0;
        stats.encoder_bridge_output_pre_encode_skipped_frames = 7;
        stats.encoder_bridge_schedule_skipped_ms = 2_016;
        stats.encoder_bridge_dropped_frames = 0;
        stats.encoder_bridge_encoded_output_frames = 119;
        stats.encoder_bridge_encoded_output_bytes = 4_096;
        stats.compositor_cpu_frames = 214;
        stats.preview_camera_capture_callback_count = 101;
        stats.preview_camera_did_drop_callback_count = 4;
        stats.preview_camera_frame_store_publications = 97;
        stats.preview_camera_sample_pts_gap_max_ms = Some(66.7);
        stats.preview_camera_selected_format_width = Some(3840);
        stats.preview_camera_selected_format_height = Some(2160);
        stats.preview_camera_actual_width = Some(1920);
        stats.preview_camera_actual_height = Some(1080);
        stats.preview_camera_capture_pixel_format = Some("BGRA".to_string());
        stats.preview_camera_drop_reasons = PreviewCameraDropReasonStats {
            frame_was_late: 1,
            out_of_buffers: 2,
            discontinuity: 1,
            unknown: 0,
        };
        stats.preview_screen_capture_callback_count = 103;
        stats.preview_screen_frame_store_publications = 100;
        stats.preview_screen_capture_gap_max_ms = Some(91.2);
        stats.preview_screen_frame_statuses = PreviewScreenFrameStatusStats {
            complete: 100,
            idle: 1,
            blank: 1,
            suspended: 0,
            started: 1,
            stopped: 0,
            unknown: 0,
        };
        stats.compositor_source_iosurface_import_frames = 60;
        stats.compositor_source_cvpixelbuffer_import_frames = 40;
        stats.compositor_source_capture_texture_reuses = 23;
        stats.compositor_camera_source_capture_texture_reuses = 11;
        stats.compositor_screen_source_capture_texture_reuses = 12;
        stats.compositor_source_texture_cache_flushes = 3;
        stats.compositor_source_import_failures = 2;
        stats.preview_camera_surface_backing = PreviewSourceSurfaceBackingStats {
            live_count: 2,
            peak_count: 4,
            estimated_bytes: 64,
            peak_estimated_bytes: 128,
            oldest_age_ms: Some(42),
        };
        stats.preview_screen_surface_backing = PreviewSourceSurfaceBackingStats {
            live_count: 3,
            peak_count: 6,
            estimated_bytes: 96,
            peak_estimated_bytes: 192,
            oldest_age_ms: Some(31),
        };
        let stats = apply_recording_frame_accounting(
            stats,
            RecordingFrameAccountingSnapshot {
                compositor_ticks: 214,
                compositor_tick_skipped: 188,
                bridge_fresh_frames: 116,
                bridge_repeated_frames: 3,
                bridge_synthetic_frames: 0,
                mf_submitted_frames: 119,
                mf_input_credit_timeouts: 2,
                mf_input_credit_wait_p95_ms: Some(12.5),
            },
        );

        let message = format_recording_frame_accounting(&stats, 6_700);
        assert_eq!(
            message,
            "Frame accounting: duration 6.7s @ target 60.0 fps (~402 frames); \
             captured: screen 59.0 fps (~395), camera n/a fps (~n/a); \
             compositor: 214 ticks, 188 intervals skipped, render 32.0 fps, 0 dropped, 214 cpu, 0 cpu-fallback; \
             source serves: screen 0 fresh / 0 held (oldest 0ms), camera 0 fresh / 0 held (oldest 0ms); \
             capture detail: camera 101 callbacks / 4 didDrop / 97 published, PTS gap max 66.7ms, native 3840x2160, output 1920x1080, pixel BGRA; screen 103 callbacks / 100 published, callback gap max 91.2ms; \
             capture attribution: camera late 1 / out-of-buffers 2 / discontinuity 1 / unknown 0; screen complete 100 / idle 1 / blank 1 / suspended 0 / started 1 / stopped 0 / unknown 0; \
             Metal sources: 60 IOSurface imports / 40 CVPixelBuffer imports / 23 held reuses (camera 11, screen 12) / 3 cache flushes / 2 import failures; \
             surface backing: camera 2 live / 4 peak (64 live bytes / 128 peak bytes, oldest 42ms), screen 3 live / 6 peak (96 live bytes / 192 peak bytes, oldest 31ms); \
             bridge input: 119 (116 fresh, 3 repeat, 0 synthetic) at 17.7 fps; \
             submitted: 119 (mf 119), coalesced-dropped 0, encoder-dropped 0; \
             output pressure: depth 0 (high-water 0), oldest n/a (high-water n/a), last progress n/a, pressure 0 / recoveries 0 / pre-encode skips 7 / schedule gaps 2016ms, stages encode 0 + fifo 0, encoded-AU drops 0; \
             encoded output: 119 frames (4096 bytes, 0 errors); \
             mf input credit: wait p95 12.5ms, 2 timeouts."
        );

        // Without a Media Foundation encoder (macOS) the MF clause is omitted
        // rather than printing zeros that read like a measurement.
        let macos = apply_recording_frame_accounting(
            starting_diagnostics("session-b", 30, "record"),
            RecordingFrameAccountingSnapshot::default(),
        );
        let message = format_recording_frame_accounting(&macos, 0);
        assert!(
            message.starts_with("Frame accounting: duration 0.0s @ target 30.0 fps (~n/a frames);")
        );
        assert!(!message.contains("mf input credit"));
        assert!(!message.contains("D3D11 media"));
    }

    /// #3116: the Iris Xe tester's 1080p30 take on the Windows D3D11 path
    /// (225 s at about 13 fps). Its compositor and writer now feed the line,
    /// and the D3D11 segment says where the frames went.
    #[test]
    fn recording_frame_accounting_names_the_windows_d3d11_path() {
        use crate::protocol::{
            WindowsD3d11MediaDiagnostics, WindowsD3d11MediaState,
            WindowsD3d11TexturePoolPressureDiagnostics, WindowsD3d11TexturePoolRoleHolds,
            WindowsD3d11TextureRoleHold,
        };
        let accounting = RecordingFrameAccounting::new();
        for _ in 0..4_946 {
            accounting.record_compositor_tick(0);
        }
        for _ in 0..1_026 {
            accounting.record_compositor_skipped_interval();
        }
        for _ in 0..2_990 {
            accounting.record_bridge_input(BridgeInputKind::Fresh);
            accounting.record_mf_submitted_frame();
        }
        let mut stats = apply_recording_frame_accounting(
            starting_diagnostics("session-d3d11", 30, "record"),
            accounting.snapshot(),
        );
        stats.encoder_bridge_input_fps = Some(13.3);
        stats.encoder_bridge_zero_copy_frames = 2_990;
        stats.encoder_bridge_encoded_output_frames = 2_990;
        stats.encoder_bridge_encoded_output_bytes = 37_942_000;
        stats.windows_d3d11_media = WindowsD3d11MediaDiagnostics {
            state: WindowsD3d11MediaState::Live,
            generation: Some(1),
            texture_import_frames: 4_946,
            encoder_gpu_samples: 3_958,
            texture_pool_pressure: Some(WindowsD3d11TexturePoolPressureDiagnostics {
                nv12_exhaustions: 1_024,
                render_pressure_skips: 1_026,
                holds: WindowsD3d11TexturePoolRoleHolds {
                    record: WindowsD3d11TextureRoleHold {
                        releases: 3_958,
                        mean_ms: Some(266.0),
                        max_ms: Some(412.5),
                    },
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };

        let message = format_recording_frame_accounting(&stats, 225_000);
        assert!(
            message.contains("duration 225.0s @ target 30.0 fps (~6750 frames)"),
            "{message}"
        );
        assert!(
            message.contains("compositor: 4946 ticks, 1026 intervals skipped"),
            "{message}"
        );
        assert!(
            message.contains("bridge input: 2990 (2990 fresh, 0 repeat, 0 synthetic) at 13.3 fps"),
            "{message}"
        );
        assert!(message.contains("submitted: 2990 (mf 2990)"), "{message}");
        assert!(
            message.contains("encoded output: 2990 frames (37942000 bytes, 0 errors)"),
            "{message}"
        );
        assert!(
            message.contains(
                "D3D11 media: 4946 composed, 1026 pressure skips (NV12 pool empty 1024, BGRA pool empty 0), record NV12 hold mean 266.0ms / max 412.5ms over 3958 releases, 3958 encoder GPU samples"
            ),
            "{message}"
        );
    }

    /// #3116 review: with separate record and stream encoders the bridge's
    /// submitted and encoded totals hold both legs, while bridge input and
    /// the Media Foundation count are the recording leg's. The line counts
    /// the recording leg and names the stream leg on its own.
    #[test]
    fn recording_frame_accounting_counts_the_recording_leg_of_a_split_session() {
        let accounting = RecordingFrameAccounting::new();
        for _ in 0..600 {
            accounting.record_bridge_input(BridgeInputKind::Fresh);
        }
        accounting.record_mf_submitted_frames(600);
        let mut stats = apply_recording_frame_accounting(
            starting_diagnostics("session-split", 30, "record+stream"),
            accounting.snapshot(),
        );
        stats.encoder_bridge_separate_output_encoders_active = true;
        stats.encoder_bridge_zero_copy_frames = 1_200;
        stats.encoder_bridge_encoded_output_frames = 1_200;
        stats.encoder_bridge_encoded_output_bytes = 9_000_000;
        stats
            .encoder_bridge_recording_role_diagnostics
            .zero_copy_frames = 600;
        stats
            .encoder_bridge_stream_role_diagnostics
            .zero_copy_frames = 600;
        stats.encoder_bridge_recording_encoded_output_frames = 600;
        stats.encoder_bridge_recording_encoded_output_bytes = 6_000_000;
        stats.encoder_bridge_stream_encoded_output_frames = 600;
        stats.encoder_bridge_stream_encoded_output_bytes = 3_000_000;
        // #3116 review: drops and errors only the stream leg had; the
        // combined counters carry them too.
        stats.encoder_bridge_stream_queue_dropped_frames = 7;
        stats.encoder_bridge_output_queue_dropped_frames = 7;
        stats.encoder_bridge_stream_dropped_frames = 5;
        stats.encoder_bridge_dropped_frames = 5;
        stats
            .encoder_bridge_stream_role_diagnostics
            .video_toolbox_probe_errors = 2;
        stats.encoder_bridge_encoded_output_errors = 2;

        let message = format_recording_frame_accounting(&stats, 20_000);
        assert!(
            message.contains("bridge input: 600 (600 fresh"),
            "{message}"
        );
        assert!(
            message.contains(
                "submitted (recording leg): 600 (mf 600), coalesced-dropped 0, encoder-dropped 0"
            ),
            "{message}"
        );
        assert!(
            message
                .contains("encoded output (recording leg): 600 frames (6000000 bytes, 0 errors)"),
            "{message}"
        );
        assert!(
            message.contains(
                "stream leg: submitted 600, coalesced-dropped 7, encoder-dropped 5, encoded 600 frames (3000000 bytes, 2 errors)"
            ),
            "{message}"
        );
        assert!(!message.contains("1200"), "{message}");

        // One encoder: the one leg, unlabelled.
        stats.encoder_bridge_separate_output_encoders_active = false;
        stats.encoder_bridge_zero_copy_frames = 600;
        stats.encoder_bridge_encoded_output_frames = 600;
        let message = format_recording_frame_accounting(&stats, 20_000);
        assert!(
            message.contains("submitted: 600 (mf 600), coalesced-dropped 7, encoder-dropped 5"),
            "{message}"
        );
        assert!(message.contains("bytes, 2 errors)"), "{message}");
        assert!(!message.contains("stream leg"), "{message}");
    }

    #[test]
    fn compositor_timing_stats_record_live_breakdown() {
        let stats = apply_compositor_timing_stats(
            idle_diagnostics(),
            46.8,
            1.2,
            12.3,
            34.5,
            0.4,
            3.9,
            4.9,
            7.2,
            0.1,
            33.6,
            72.0,
        );

        assert_eq!(stats.compositor_source_fetch_p95_ms, Some(46.8));
        assert_eq!(stats.compositor_scene_snapshot_p95_ms, Some(1.2));
        assert_eq!(stats.compositor_camera_frame_fetch_p95_ms, Some(12.3));
        assert_eq!(stats.compositor_screen_frame_fetch_p95_ms, Some(34.5));
        assert_eq!(stats.compositor_gpu_prepare_p95_ms, Some(0.4));
        assert_eq!(stats.compositor_gpu_source_texture_p95_ms, Some(3.9));
        assert_eq!(stats.compositor_gpu_command_wait_p95_ms, Some(4.9));
        assert_eq!(stats.compositor_gpu_total_p95_ms, Some(7.2));
        assert_eq!(stats.compositor_frame_store_publish_p95_ms, Some(0.1));
        assert_eq!(stats.compositor_tick_gap_p95_ms, Some(33.6));
        assert_eq!(stats.compositor_tick_gap_max_ms, Some(72.0));
    }

    #[test]
    fn compositor_source_import_stats_record_source_counters() {
        let stats = apply_compositor_source_import_stats(
            idle_diagnostics(),
            CompositorSourceImportStats {
                iosurface_frames: 11,
                cvpixelbuffer_frames: 7,
                byte_upload_frames: 5,
                capture_texture_reuses: 13,
                camera_capture_texture_reuses: 8,
                screen_capture_texture_reuses: 5,
                texture_cache_flushes: 3,
                import_failures: 2,
                camera_iosurface_frames: 1,
                camera_cvpixelbuffer_frames: 7,
                camera_byte_upload_frames: 3,
                camera_import_failures: 1,
                screen_iosurface_frames: 10,
                screen_cvpixelbuffer_frames: 0,
                screen_byte_upload_frames: 2,
                screen_import_failures: 1,
                import_time_ms: 4.5,
            },
            1.7,
        );

        assert_eq!(stats.compositor_source_iosurface_import_frames, 11);
        assert_eq!(stats.compositor_source_cvpixelbuffer_import_frames, 7);
        assert_eq!(stats.compositor_source_byte_upload_frames, 5);
        assert_eq!(stats.compositor_source_capture_texture_reuses, 13);
        assert_eq!(stats.compositor_camera_source_capture_texture_reuses, 8);
        assert_eq!(stats.compositor_screen_source_capture_texture_reuses, 5);
        assert_eq!(stats.compositor_source_texture_cache_flushes, 3);
        assert_eq!(stats.compositor_source_import_failures, 2);
        assert_eq!(stats.compositor_camera_source_iosurface_import_frames, 1);
        assert_eq!(
            stats.compositor_camera_source_cvpixelbuffer_import_frames,
            7
        );
        assert_eq!(stats.compositor_camera_source_byte_upload_frames, 3);
        assert_eq!(stats.compositor_camera_source_import_failures, 1);
        assert_eq!(stats.compositor_screen_source_iosurface_import_frames, 10);
        assert_eq!(
            stats.compositor_screen_source_cvpixelbuffer_import_frames,
            0
        );
        assert_eq!(stats.compositor_screen_source_byte_upload_frames, 2);
        assert_eq!(stats.compositor_screen_source_import_failures, 1);
        assert_eq!(stats.compositor_source_import_p95_ms, Some(1.7));
    }

    #[test]
    fn preview_screen_capture_timing_stats_record_source_cadence() {
        let stats = apply_preview_screen_capture_timing_stats(
            idle_diagnostics(),
            PreviewScreenCaptureTimingStats {
                capture_gap_p95_ms: Some(33.4),
                capture_gap_max_ms: Some(91.2),
                pixel_buffer_lock_p95_ms: Some(0.2),
                row_copy_p95_ms: Some(8.7),
                publish_p95_ms: Some(1.1),
                frame_bytes: 8_294_400,
                capture_queue_depth: 3,
            },
        );

        assert_eq!(stats.preview_screen_capture_gap_p95_ms, Some(33.4));
        assert_eq!(stats.preview_screen_capture_gap_max_ms, Some(91.2));
        assert_eq!(stats.preview_screen_pixel_buffer_lock_p95_ms, Some(0.2));
        assert_eq!(stats.preview_screen_row_copy_p95_ms, Some(8.7));
        assert_eq!(stats.preview_screen_publish_p95_ms, Some(1.1));
        assert_eq!(stats.preview_screen_frame_bytes, 8_294_400);
        assert_eq!(stats.preview_screen_capture_queue_depth, 3);
    }

    #[test]
    fn capture_pressure_stats_preserve_callback_status_and_surface_accounting() {
        let stats = apply_preview_camera_capture_stats(
            idle_diagnostics(),
            PreviewCameraCaptureStats {
                callback_count: 101,
                did_drop_callback_count: 4,
                frame_store_publications: 97,
                callback_age_ms: Some(11),
                latest_sequence: Some(97),
                pixel_format: Some("BGRA".to_string()),
                drop_reasons: PreviewCameraDropReasonStats {
                    frame_was_late: 1,
                    out_of_buffers: 2,
                    discontinuity: 1,
                    unknown: 0,
                },
            },
        );
        let stats = apply_preview_screen_capture_stats(
            stats,
            PreviewScreenCaptureStats {
                callback_count: 103,
                frame_store_publications: 100,
                callback_age_ms: Some(8),
                latest_sequence: Some(100),
                frame_statuses: PreviewScreenFrameStatusStats {
                    complete: 100,
                    idle: 1,
                    blank: 1,
                    suspended: 0,
                    started: 1,
                    stopped: 0,
                    unknown: 0,
                },
            },
        );
        let stats = apply_preview_source_frame_store_stats(
            stats,
            FrameStoreStats {
                surface_backing_live_count: 2,
                surface_backing_peak_count: 4,
                surface_backing_estimated_bytes: 64,
                surface_backing_peak_estimated_bytes: 128,
                surface_backing_oldest_age_ms: Some(42),
                ..Default::default()
            },
            FrameStoreStats {
                surface_backing_live_count: 3,
                surface_backing_peak_count: 6,
                surface_backing_estimated_bytes: 96,
                surface_backing_peak_estimated_bytes: 192,
                surface_backing_oldest_age_ms: Some(31),
                ..Default::default()
            },
        );

        assert_eq!(stats.preview_camera_capture_callback_count, 101);
        assert_eq!(stats.preview_camera_did_drop_callback_count, 4);
        assert_eq!(stats.preview_camera_drop_reasons.out_of_buffers, 2);
        assert_eq!(stats.preview_camera_surface_backing.live_count, 2);
        assert_eq!(stats.preview_camera_surface_backing.oldest_age_ms, Some(42));
        assert_eq!(stats.preview_screen_capture_callback_count, 103);
        assert_eq!(stats.preview_screen_frame_statuses.complete, 100);
        assert_eq!(stats.preview_screen_surface_backing.peak_count, 6);
    }

    #[test]
    fn preview_screen_source_stats_record_dimension_evidence() {
        let stats = apply_preview_screen_source_stats(
            idle_diagnostics(),
            &PreviewScreenStatus {
                state: PreviewScreenState::Live,
                source_id: Some("screen:screencapturekit:1".to_string()),
                source_kind: Some(PreviewScreenSourceKind::Screen),
                target_fps: 30,
                width: Some(3840),
                height: Some(2160),
                native_width: Some(3840),
                native_height: Some(2160),
                requested_width: Some(3840),
                requested_height: Some(2160),
                actual_width: Some(3840),
                actual_height: Some(2160),
                iosurface_available: Some(true),
                d3d11_texture_available: Some(true),
                source_fps: Some(30.0),
                frame_age_ms: Some(12),
                frames_captured: 90,
                dropped_frames: 0,
                sequence: Some(90),
                include_cursor: true,
                exclude_current_process_windows: true,
                updated_at: "2026-06-08T00:00:00Z".to_string(),
                message: Some("screen stream started".to_string()),
                matched_protected_window_ids: None,
            },
        );

        assert_eq!(stats.preview_screen_native_width, Some(3840));
        assert_eq!(stats.preview_screen_native_height, Some(2160));
        assert_eq!(stats.preview_screen_requested_width, Some(3840));
        assert_eq!(stats.preview_screen_requested_height, Some(2160));
        assert_eq!(stats.preview_screen_actual_width, Some(3840));
        assert_eq!(stats.preview_screen_actual_height, Some(2160));
        assert_eq!(stats.preview_screen_iosurface_available, Some(true));
        assert_eq!(stats.preview_screen_d3d11_texture_available, Some(true));
        assert_eq!(
            stats.preview_screen_message.as_deref(),
            Some("screen stream started")
        );
    }

    #[test]
    fn preview_camera_capture_timing_stats_record_source_cadence() {
        let stats = apply_preview_camera_capture_timing_stats(
            idle_diagnostics(),
            PreviewCameraCaptureTimingStats {
                capture_gap_p95_ms: Some(33.1),
                capture_gap_p99_ms: Some(48.9),
                capture_gap_max_ms: Some(72.4),
                sample_pts_gap_p95_ms: Some(33.3),
                sample_pts_gap_p99_ms: Some(50.0),
                sample_pts_gap_max_ms: Some(66.7),
                pixel_buffer_lock_p95_ms: Some(0.3),
                row_copy_p95_ms: Some(4.2),
                publish_p95_ms: Some(0.8),
                frame_bytes: 3_686_400,
            },
        );

        assert_eq!(stats.preview_camera_capture_gap_p95_ms, Some(33.1));
        assert_eq!(stats.preview_camera_capture_gap_p99_ms, Some(48.9));
        assert_eq!(stats.preview_camera_capture_gap_max_ms, Some(72.4));
        assert_eq!(stats.preview_camera_sample_pts_gap_p95_ms, Some(33.3));
        assert_eq!(stats.preview_camera_sample_pts_gap_p99_ms, Some(50.0));
        assert_eq!(stats.preview_camera_sample_pts_gap_max_ms, Some(66.7));
        assert_eq!(stats.preview_camera_pixel_buffer_lock_p95_ms, Some(0.3));
        assert_eq!(stats.preview_camera_row_copy_p95_ms, Some(4.2));
        assert_eq!(stats.preview_camera_publish_p95_ms, Some(0.8));
        assert_eq!(stats.preview_camera_frame_bytes, 3_686_400);
    }

    #[test]
    fn preview_camera_source_stats_record_format_and_state_evidence() {
        let stats = apply_preview_camera_source_stats(
            idle_diagnostics(),
            &PreviewCameraStatus {
                state: PreviewCameraState::Live,
                camera_id: Some("camera:avfoundation-native:abc".to_string()),
                device_unique_id: Some("device-abc".to_string()),
                target_fps: 60,
                width: Some(1920),
                height: Some(1080),
                requested_width: Some(3840),
                requested_height: Some(2160),
                actual_width: Some(1920),
                actual_height: Some(1080),
                selected_format_width: Some(1920),
                selected_format_height: Some(1080),
                selected_format_min_fps: Some(1.0),
                selected_format_max_fps: Some(60.0),
                source_fps: Some(59.94),
                frame_age_ms: Some(8),
                frames_captured: 120,
                dropped_frames: 0,
                sequence: Some(120),
                updated_at: "2026-06-08T00:00:00Z".to_string(),
                message: Some("Live".to_string()),
                no_video: None,
                system_effect: None,
                camera_background: None,
            },
        );

        assert_eq!(stats.preview_camera_state, Some(PreviewCameraState::Live));
        assert_eq!(
            stats.preview_camera_device_unique_id.as_deref(),
            Some("device-abc")
        );
        assert_eq!(stats.preview_camera_requested_width, Some(3840));
        assert_eq!(stats.preview_camera_requested_height, Some(2160));
        assert_eq!(stats.preview_camera_actual_width, Some(1920));
        assert_eq!(stats.preview_camera_actual_height, Some(1080));
        assert_eq!(stats.preview_camera_selected_format_width, Some(1920));
        assert_eq!(stats.preview_camera_selected_format_max_fps, Some(60.0));
    }

    fn screen_status_with_drops(dropped_frames: u64, frames_captured: u64) -> PreviewScreenStatus {
        PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some("screen:screencapturekit:1".to_string()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: 30,
            width: Some(1920),
            height: Some(1080),
            native_width: Some(1920),
            native_height: Some(1080),
            requested_width: Some(1920),
            requested_height: Some(1080),
            actual_width: Some(1920),
            actual_height: Some(1080),
            iosurface_available: Some(true),
            d3d11_texture_available: Some(false),
            source_fps: Some(30.0),
            frame_age_ms: Some(12),
            frames_captured,
            dropped_frames,
            sequence: Some(frames_captured),
            include_cursor: true,
            exclude_current_process_windows: true,
            updated_at: "2026-11-04T00:00:00Z".to_string(),
            message: None,
            matched_protected_window_ids: None,
        }
    }

    fn camera_status_with_drops(dropped_frames: u64, frames_captured: u64) -> PreviewCameraStatus {
        PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some("camera:avfoundation-native:abc".to_string()),
            device_unique_id: Some("device-abc".to_string()),
            target_fps: 30,
            width: Some(1920),
            height: Some(1080),
            requested_width: Some(1920),
            requested_height: Some(1080),
            actual_width: Some(1920),
            actual_height: Some(1080),
            selected_format_width: Some(1920),
            selected_format_height: Some(1080),
            selected_format_min_fps: Some(1.0),
            selected_format_max_fps: Some(30.0),
            source_fps: Some(30.0),
            frame_age_ms: Some(8),
            frames_captured,
            dropped_frames,
            sequence: Some(frames_captured),
            updated_at: "2026-11-04T00:00:00Z".to_string(),
            message: Some("Live".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        }
    }

    /// #981: the screen status carries a run total. Drops name the capture
    /// stage when they grow, and an old total never keeps naming it.
    #[test]
    fn preview_screen_drops_flag_capture_only_while_they_grow() {
        let dropping =
            apply_preview_screen_source_stats(idle_diagnostics(), &screen_status_with_drops(3, 90));
        assert_eq!(dropping.bottleneck, DiagnosticBottleneck::Capture);
        assert_eq!(dropping.preview_screen_dropped_frames, 3);

        let mut settled = dropping.clone();
        settled.bottleneck = DiagnosticBottleneck::None;
        let same_total =
            apply_preview_screen_source_stats(settled.clone(), &screen_status_with_drops(3, 120));
        assert_eq!(same_total.bottleneck, DiagnosticBottleneck::None);
        assert_eq!(same_total.preview_screen_dropped_frames, 3);

        let growing =
            apply_preview_screen_source_stats(same_total, &screen_status_with_drops(4, 150));
        assert_eq!(growing.bottleneck, DiagnosticBottleneck::Capture);

        // A new run starts its counter at zero: not a drop, not a slowdown.
        let new_run = apply_preview_screen_source_stats(settled, &screen_status_with_drops(0, 1));
        assert_eq!(new_run.bottleneck, DiagnosticBottleneck::None);
        assert_eq!(new_run.preview_screen_dropped_frames, 0);
    }

    #[test]
    fn preview_camera_drops_flag_capture_only_while_they_grow() {
        let dropping =
            apply_preview_camera_source_stats(idle_diagnostics(), &camera_status_with_drops(2, 60));
        assert_eq!(dropping.bottleneck, DiagnosticBottleneck::Capture);
        assert_eq!(dropping.preview_camera_dropped_frames, 2);

        let mut settled = dropping;
        settled.bottleneck = DiagnosticBottleneck::None;
        let same_total =
            apply_preview_camera_source_stats(settled, &camera_status_with_drops(2, 90));
        assert_eq!(same_total.bottleneck, DiagnosticBottleneck::None);

        let growing =
            apply_preview_camera_source_stats(same_total, &camera_status_with_drops(5, 120));
        assert_eq!(growing.bottleneck, DiagnosticBottleneck::Capture);
        assert_eq!(growing.preview_camera_dropped_frames, 5);
    }

    /// #981: one frame dropped while a stream leg reconnected must not read as
    /// "Encoder" for the rest of the session. Only new drops do.
    #[test]
    fn encoder_bridge_drops_flag_encoder_only_while_they_grow() {
        let healthy_bridge = |dropped_frames: u64| EncoderBridgeDiagnosticSnapshot {
            input_fps: Some(30.0),
            encoder_speed: Some(1.0),
            dropped_frames,
            ..Default::default()
        };
        let stats = apply_encoder_bridge_stats(idle_diagnostics(), healthy_bridge(0), 30);
        assert_eq!(stats.bottleneck, DiagnosticBottleneck::None);

        let dropping = apply_encoder_bridge_stats(stats, healthy_bridge(1), 30);
        assert_eq!(dropping.bottleneck, DiagnosticBottleneck::Encoder);
        assert_eq!(dropping.dropped_frames, 1);
        assert_eq!(dropping.encoder_bridge_dropped_frames, 1);

        let settled = apply_encoder_bridge_stats(dropping, healthy_bridge(1), 30);
        assert_eq!(settled.bottleneck, DiagnosticBottleneck::None);
        // The session total stays visible; only the verdict moved on.
        assert_eq!(settled.dropped_frames, 1);
        assert_eq!(settled.encoder_bridge_dropped_frames, 1);

        let dropping_again = apply_encoder_bridge_stats(settled, healthy_bridge(3), 30);
        assert_eq!(dropping_again.bottleneck, DiagnosticBottleneck::Encoder);
    }

    #[test]
    fn stream_health_drops_flag_encoder_only_while_they_grow() {
        let health = |session_id: &str, dropped_frames: u64| StreamHealth {
            session_id: session_id.to_string(),
            fps: Some(30.0),
            dropped_frames: Some(dropped_frames),
            speed: Some(1.0),
            bitrate_kbps: Some(6_000.0),
            total_bytes: Some(1_024),
            duplicated_frames: Some(0),
            created_at: "now".to_string(),
        };
        let mut stats = idle_diagnostics();
        stats.capture_fps = Some(30.0);
        stats.render_fps = Some(30.0);

        let dropping = apply_stream_health(stats, &health("session", 1), 30);
        assert_eq!(dropping.bottleneck, DiagnosticBottleneck::Encoder);
        assert_eq!(dropping.dropped_frames, 1);

        let settled = apply_stream_health(dropping, &health("session", 1), 30);
        assert_eq!(settled.bottleneck, DiagnosticBottleneck::None);
        assert_eq!(settled.dropped_frames, 1);

        let dropping_again = apply_stream_health(settled, &health("session", 2), 30);
        assert_eq!(dropping_again.bottleneck, DiagnosticBottleneck::Encoder);

        // A new session's first drops are new, whatever the old total was.
        let next_session = apply_stream_health(dropping_again, &health("session-2", 1), 30);
        assert_eq!(next_session.bottleneck, DiagnosticBottleneck::Encoder);
        let next_settled = apply_stream_health(next_session, &health("session-2", 1), 30);
        assert_eq!(next_settled.bottleneck, DiagnosticBottleneck::None);
    }

    #[test]
    fn preview_camera_capability_stats_record_format_matrix() {
        let stats = apply_preview_camera_capability_stats(
            idle_diagnostics(),
            Some("camera:avfoundation-native:abc".to_string()),
            vec![CameraCapabilityFormat {
                width: 3840,
                height: 2160,
                min_fps: 29.97,
                max_fps: 60.0,
            }],
            None,
        );

        assert_eq!(
            stats.preview_camera_capability_device_id.as_deref(),
            Some("camera:avfoundation-native:abc")
        );
        assert_eq!(stats.preview_camera_capability_formats.len(), 1);
        assert_eq!(stats.preview_camera_capability_formats[0].width, 3840);
        assert_eq!(stats.preview_camera_capability_error, None);
    }

    /// One tick skipped at Record named the Preview as the slowdown for the
    /// whole recording. It is one only while the app is late.
    #[test]
    fn an_old_skipped_tick_is_no_slowdown() {
        let bottleneck = |render_fps, late_fps| {
            apply_compositor_stats(
                idle_diagnostics(),
                30,
                PreviewTransport::NativeSurface,
                PreviewSurfaceBacking::CaMetalLayer,
                CompositorBackend::Metal,
                None,
                CompositorCpuFrameCounts::default(),
                render_fps,
                12,
                52_200,
                late_fps,
                1,
                4.0,
                8.0,
                12.0,
            )
            .bottleneck
        };
        assert_eq!(bottleneck(30.0, 0.0), DiagnosticBottleneck::None);
        assert_eq!(bottleneck(29.5, 0.5), DiagnosticBottleneck::None);
        assert_eq!(bottleneck(28.0, 3.5), DiagnosticBottleneck::Preview);
        assert_eq!(bottleneck(26.0, 0.0), DiagnosticBottleneck::Preview);
    }

    #[test]
    fn compositor_stats_clear_preview_present_metrics_without_surface() {
        let visible = apply_compositor_stats(
            idle_diagnostics(),
            30,
            PreviewTransport::ElectronProofSurface,
            PreviewSurfaceBacking::ElectronBrowserWindow,
            CompositorBackend::Metal,
            None,
            CompositorCpuFrameCounts::default(),
            60.0,
            12,
            1,
            1.5,
            2,
            4.0,
            8.0,
            12.0,
        );

        assert_eq!(visible.preview_late_fps, 1.5);

        let hidden = apply_compositor_stats(
            visible,
            30,
            PreviewTransport::Unavailable,
            PreviewSurfaceBacking::None,
            CompositorBackend::Metal,
            None,
            CompositorCpuFrameCounts::default(),
            60.0,
            13,
            3,
            2.5,
            4,
            5.0,
            9.0,
            13.0,
        );

        assert_eq!(hidden.render_fps, Some(60.0));
        assert_eq!(hidden.preview_transport, PreviewTransport::Unavailable);
        assert_eq!(hidden.preview_surface_backing, PreviewSurfaceBacking::None);
        assert_eq!(hidden.preview_target_fps, None);
        assert_eq!(hidden.preview_frame_age_ms, None);
        assert_eq!(hidden.preview_present_fps, None);
        assert_eq!(hidden.preview_input_to_present_latency_p95_ms, None);
        assert_eq!(hidden.preview_input_to_present_latency_p99_ms, None);
        assert_eq!(hidden.preview_render_frame_time_p95_ms, None);
        assert_eq!(hidden.preview_repeated_frames, 0);
        assert_eq!(hidden.preview_late_fps, 0.0);
        assert_eq!(hidden.preview_latency_ms, None);
        assert_eq!(hidden.preview_dropped_frames, 0);
    }

    #[test]
    fn idle_encoder_bridge_role_process_diagnostics_keep_camel_case_wire_contract() {
        let wire = serde_json::to_value(idle_diagnostics()).expect("diagnostics serialize");

        assert_eq!(wire["encoderBridgeRecordingRawVideoCopiedFrames"], 0);
        assert_eq!(wire["encoderBridgeStreamRawVideoCopiedFrames"], 0);
        assert_eq!(wire["encoderBridgeRecordingDroppedFrames"], 0);
        assert_eq!(wire["encoderBridgeStreamDroppedFrames"], 0);
        assert!(wire["encoderBridgeRecordingEncoderSpeed"].is_null());
        assert!(wire["encoderBridgeStreamEncoderSpeed"].is_null());
        assert_eq!(wire["encoderBridgeOutputQueueHighWaterFrames"], 0);
        for field in [
            "encoderBridgeOutputQueueOldestFrameAgeMs",
            "encoderBridgeOutputQueueOldestFrameAgeHighWaterMs",
            "encoderBridgeOutputLastProgressAgeMs",
        ] {
            assert!(
                wire.get(field).is_none(),
                "unobserved encoder output age {field} must be absent, not null"
            );
        }
        assert_eq!(wire["encoderBridgeOutputPressureRecoveryEvents"], 0);
        assert_eq!(wire["encoderBridgeOutputPreEncodeSkippedFrames"], 0);
        assert_eq!(wire["encoderBridgeEncodedAccessUnitDroppedFrames"], 0);
    }

    #[test]
    fn encoder_bridge_stats_filter_invalid_speed_and_fps_before_wire() {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.5] {
            let stats = apply_encoder_bridge_stats(
                starting_diagnostics("invalid-bridge", 30, "encoder-bridge"),
                EncoderBridgeDiagnosticSnapshot {
                    input_fps: Some(invalid),
                    encoder_speed: Some(invalid),
                    recording_encoder_speed: Some(invalid),
                    stream_encoder_speed: Some(invalid),
                    recording_input_fps: Some(invalid),
                    stream_input_fps: Some(invalid),
                    ..Default::default()
                },
                30,
            );

            assert_eq!(stats.capture_fps, None);
            assert_eq!(stats.encoder_speed, None);
            assert_eq!(stats.encoder_bridge_input_fps, None);
            assert_eq!(stats.encoder_bridge_recording_encoder_speed, None);
            assert_eq!(stats.encoder_bridge_stream_encoder_speed, None);
            assert_eq!(stats.encoder_bridge_recording_input_fps, None);
            assert_eq!(stats.encoder_bridge_stream_input_fps, None);

            let wire = serde_json::to_value(stats).expect("finite diagnostics serialize");
            for field in [
                "captureFps",
                "encoderSpeed",
                "encoderBridgeInputFps",
                "encoderBridgeRecordingEncoderSpeed",
                "encoderBridgeStreamEncoderSpeed",
                "encoderBridgeRecordingInputFps",
                "encoderBridgeStreamInputFps",
            ] {
                assert!(
                    wire[field].is_null(),
                    "invalid encoder statistic {field} must not reach the wire"
                );
            }
        }
    }

    #[test]
    fn encoder_bridge_stats_feed_capture_and_encoder_health() {
        let stats = apply_encoder_bridge_stats(
            starting_diagnostics("bridge", 30, "encoder-bridge"),
            EncoderBridgeDiagnosticSnapshot {
                queue_depth: 1,
                output_queue_high_water_frames: 1,
                output_queue_oldest_frame_age_ms: Some(10),
                output_queue_oldest_frame_age_high_water_ms: Some(10),
                output_last_progress_age_ms: Some(2),
                output_queue_capacity_pressure_events: 0,
                output_pressure_recovery_events: 0,
                output_queue_dropped_frames: 0,
                output_pre_encode_skipped_frames: 0,
                video_toolbox_pending_encode_frames: 1,
                video_toolbox_pending_fifo_frames: 0,
                encoded_access_unit_dropped_frames: 0,
                recording_output_pressure: Default::default(),
                stream_output_pressure: Default::default(),
                recording_role_diagnostics: Default::default(),
                stream_role_diagnostics: Default::default(),
                input_fps: Some(29.8),
                dropped_frames: 0,
                encoder_speed: Some(1.02),
                recording_dropped_frames: 0,
                stream_dropped_frames: 0,
                recording_encoder_speed: Some(1.02),
                stream_encoder_speed: None,
                repeated_fed_frames: 0,
                repeated_frame_bursts: 0,
                max_repeated_frame_run: 0,
                synthetic_fallback_frames: 0,
                source_to_encode_age_ms: None,
                source_to_encode_age_p95_ms: None,
                repeated_frame_age_p95_ms: None,
                repeated_frame_age_max_ms: None,
                metal_target_frames: 0,
                raw_video_copied_frames: 0,
                recording_raw_video_copied_frames: 0,
                stream_raw_video_copied_frames: 0,
                metal_target_copied_frames: 0,
                metal_target_handle_frames: 0,
                zero_copy_frames: 0,
                video_toolbox_probe_frames: 0,
                video_toolbox_probe_bytes: 0,
                video_toolbox_probe_errors: 0,
                video_toolbox_output_frames: 0,
                video_toolbox_output_bytes: 0,
                video_toolbox_output_encode_ms: None,
                recording_output_width: None,
                recording_output_height: None,
                recording_output_fps: None,
                recording_output_bitrate_kbps: None,
                stream_output_width: None,
                stream_output_height: None,
                stream_output_fps: None,
                stream_output_bitrate_kbps: None,
                active_video_toolbox_output_encoders: 0,
                active_encoded_output_encoders: 0,
                recording_video_toolbox_output_frames: 0,
                recording_video_toolbox_output_bytes: 0,
                stream_video_toolbox_output_frames: 0,
                stream_video_toolbox_output_bytes: 0,
                separate_output_encoders_active: false,
                compositor_wait_p95_ms: None,
                video_toolbox_submit_p95_ms: None,
                raw_video_fifo_write_p95_ms: None,
                video_toolbox_fifo_write_p95_ms: None,
                video_toolbox_fifo_enqueue_p95_ms: None,
                video_toolbox_fifo_enqueue_max_ms: None,
                writer_loop_p95_ms: None,
                writer_sleep_p95_ms: None,
                writer_active_p95_ms: None,
                deadline_lag_p95_ms: None,
                deadline_lag_max_ms: None,
                late_deadline_ticks: 0,
                schedule_skipped_ms: 0,
                recording_input_fps: None,
                stream_input_fps: None,
                recording_queue_depth: 1,
                recording_queue_oldest_frame_age_ms: Some(10),
                recording_queue_capacity_pressure_events: 0,
                recording_queue_dropped_frames: 0,
                stream_queue_depth: 0,
                stream_queue_oldest_frame_age_ms: None,
                stream_queue_capacity_pressure_events: 0,
                stream_queue_dropped_frames: 0,
                recording_writer_loop_p95_ms: None,
                stream_writer_loop_p95_ms: None,
                recording_writer_active_p95_ms: None,
                stream_writer_active_p95_ms: None,
                recording_video_toolbox_fifo_enqueue_p95_ms: None,
                stream_video_toolbox_fifo_enqueue_p95_ms: None,
                recording_video_toolbox_fifo_enqueue_max_ms: None,
                stream_video_toolbox_fifo_enqueue_max_ms: None,
                stream_measured_bitrate_kbps: None,
                stream_output_total_bytes: None,
                stream_video_toolbox_fifo_write_p95_ms: None,
                stream_queue_age_p95_ms: None,
                stream_queue_depth_trips: None,
                stream_queue_age_trips: None,
                stream_queue_last_trip: None,
                stream_delivery: None,
                error: None,
            },
            30,
        );

        assert_eq!(stats.encoder_bridge_queue_depth, 1);
        assert_eq!(stats.encoder_bridge_input_fps, Some(29.8));
        assert_eq!(stats.capture_fps, Some(29.8));
        assert_eq!(stats.encoder_speed, Some(1.02));
        assert_eq!(stats.bottleneck, DiagnosticBottleneck::None);

        let lagging = apply_encoder_bridge_stats(
            stats,
            EncoderBridgeDiagnosticSnapshot {
                queue_depth: 5,
                output_queue_high_water_frames: 16,
                output_queue_oldest_frame_age_ms: Some(180),
                output_queue_oldest_frame_age_high_water_ms: Some(528),
                output_last_progress_age_ms: Some(12),
                output_queue_capacity_pressure_events: 4,
                output_pressure_recovery_events: 1,
                output_queue_dropped_frames: 2,
                output_pre_encode_skipped_frames: 3,
                video_toolbox_pending_encode_frames: 2,
                video_toolbox_pending_fifo_frames: 3,
                encoded_access_unit_dropped_frames: 0,
                recording_output_pressure: Default::default(),
                stream_output_pressure: Default::default(),
                recording_role_diagnostics: Default::default(),
                stream_role_diagnostics: Default::default(),
                input_fps: Some(28.0),
                dropped_frames: 3,
                encoder_speed: Some(0.5),
                recording_dropped_frames: 1,
                stream_dropped_frames: 2,
                recording_encoder_speed: Some(0.75),
                stream_encoder_speed: Some(0.5),
                repeated_fed_frames: 5,
                repeated_frame_bursts: 3,
                max_repeated_frame_run: 2,
                synthetic_fallback_frames: 1,
                source_to_encode_age_ms: Some(40),
                source_to_encode_age_p95_ms: Some(24.0),
                repeated_frame_age_p95_ms: Some(35.0),
                repeated_frame_age_max_ms: Some(38),
                metal_target_frames: 24,
                raw_video_copied_frames: 80,
                recording_raw_video_copied_frames: 50,
                stream_raw_video_copied_frames: 30,
                metal_target_copied_frames: 24,
                metal_target_handle_frames: 24,
                zero_copy_frames: 0,
                video_toolbox_probe_frames: 12,
                video_toolbox_probe_bytes: 4096,
                video_toolbox_probe_errors: 1,
                video_toolbox_output_frames: 10,
                video_toolbox_output_bytes: 8192,
                video_toolbox_output_encode_ms: Some(43),
                recording_output_width: Some(3840),
                recording_output_height: Some(2160),
                recording_output_fps: Some(30),
                recording_output_bitrate_kbps: Some(30_000),
                stream_output_width: Some(1920),
                stream_output_height: Some(1080),
                stream_output_fps: Some(30),
                stream_output_bitrate_kbps: Some(6000),
                active_video_toolbox_output_encoders: 2,
                active_encoded_output_encoders: 2,
                recording_video_toolbox_output_frames: 10,
                recording_video_toolbox_output_bytes: 8192,
                stream_video_toolbox_output_frames: 8,
                stream_video_toolbox_output_bytes: 4096,
                separate_output_encoders_active: true,
                compositor_wait_p95_ms: Some(5.0),
                video_toolbox_submit_p95_ms: Some(2.0),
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
                schedule_skipped_ms: 0,
                recording_input_fps: Some(29.0),
                stream_input_fps: Some(28.0),
                recording_queue_depth: 2,
                recording_queue_oldest_frame_age_ms: Some(180),
                recording_queue_capacity_pressure_events: 1,
                recording_queue_dropped_frames: 0,
                stream_queue_depth: 3,
                stream_queue_oldest_frame_age_ms: Some(90),
                stream_queue_capacity_pressure_events: 3,
                stream_queue_dropped_frames: 2,
                recording_writer_loop_p95_ms: Some(12.0),
                stream_writer_loop_p95_ms: Some(16.0),
                recording_writer_active_p95_ms: Some(4.0),
                stream_writer_active_p95_ms: Some(6.0),
                recording_video_toolbox_fifo_enqueue_p95_ms: Some(7.0),
                stream_video_toolbox_fifo_enqueue_p95_ms: Some(9.0),
                recording_video_toolbox_fifo_enqueue_max_ms: Some(14.0),
                stream_video_toolbox_fifo_enqueue_max_ms: Some(18.0),
                stream_measured_bitrate_kbps: None,
                stream_output_total_bytes: None,
                stream_video_toolbox_fifo_write_p95_ms: None,
                stream_queue_age_p95_ms: None,
                stream_queue_depth_trips: None,
                stream_queue_age_trips: None,
                stream_queue_last_trip: None,
                stream_delivery: None,
                error: None,
            },
            30,
        );

        assert_eq!(lagging.encoder_bridge_dropped_frames, 3);
        assert_eq!(lagging.encoder_bridge_recording_dropped_frames, 1);
        assert_eq!(lagging.encoder_bridge_stream_dropped_frames, 2);
        assert_eq!(lagging.encoder_bridge_recording_encoder_speed, Some(0.75));
        assert_eq!(lagging.encoder_bridge_stream_encoder_speed, Some(0.5));
        assert_eq!(lagging.encoder_bridge_queue_depth, 5);
        assert_eq!(lagging.encoder_bridge_output_queue_high_water_frames, 16);
        assert_eq!(
            lagging.encoder_bridge_output_queue_oldest_frame_age_ms,
            Some(180)
        );
        assert_eq!(
            lagging.encoder_bridge_output_queue_oldest_frame_age_high_water_ms,
            Some(528)
        );
        assert_eq!(lagging.encoder_bridge_output_last_progress_age_ms, Some(12));
        assert_eq!(
            lagging.encoder_bridge_output_queue_capacity_pressure_events,
            4
        );
        assert_eq!(lagging.encoder_bridge_output_pressure_recovery_events, 1);
        assert_eq!(lagging.encoder_bridge_output_queue_dropped_frames, 2);
        assert_eq!(lagging.encoder_bridge_output_pre_encode_skipped_frames, 3);
        assert_eq!(
            lagging.encoder_bridge_video_toolbox_pending_encode_frames,
            2
        );
        assert_eq!(lagging.encoder_bridge_video_toolbox_pending_fifo_frames, 3);
        assert_eq!(lagging.encoder_bridge_encoded_access_unit_dropped_frames, 0);
        assert_eq!(lagging.encoder_bridge_recording_queue_depth, 2);
        assert_eq!(
            lagging.encoder_bridge_recording_queue_oldest_frame_age_ms,
            Some(180)
        );
        assert_eq!(
            lagging.encoder_bridge_recording_queue_capacity_pressure_events,
            1
        );
        assert_eq!(lagging.encoder_bridge_recording_queue_dropped_frames, 0);
        assert_eq!(lagging.encoder_bridge_stream_queue_depth, 3);
        assert_eq!(
            lagging.encoder_bridge_stream_queue_oldest_frame_age_ms,
            Some(90)
        );
        assert_eq!(
            lagging.encoder_bridge_stream_queue_capacity_pressure_events,
            3
        );
        assert_eq!(lagging.encoder_bridge_stream_queue_dropped_frames, 2);
        assert_eq!(lagging.encoder_bridge_repeated_frames, 5);
        assert_eq!(lagging.encoder_bridge_repeated_frame_bursts, 3);
        assert_eq!(lagging.encoder_bridge_max_repeated_frame_run, 2);
        assert_eq!(lagging.encoder_bridge_synthetic_frames, 1);
        assert_eq!(lagging.encoder_bridge_source_age_ms, Some(40));
        assert_eq!(lagging.encoder_bridge_source_age_p95_ms, Some(24.0));
        assert_eq!(lagging.encoder_bridge_repeated_frame_age_p95_ms, Some(35.0));
        assert_eq!(lagging.encoder_bridge_repeated_frame_age_max_ms, Some(38));
        assert_eq!(lagging.encoder_bridge_metal_target_frames, 24);
        assert_eq!(lagging.encoder_bridge_raw_video_copied_frames, 80);
        assert_eq!(lagging.encoder_bridge_recording_raw_video_copied_frames, 50);
        assert_eq!(lagging.encoder_bridge_stream_raw_video_copied_frames, 30);
        assert_eq!(lagging.encoder_bridge_metal_target_copied_frames, 24);
        assert_eq!(lagging.encoder_bridge_metal_target_handle_frames, 24);
        assert_eq!(lagging.encoder_bridge_zero_copy_frames, 0);
        assert_eq!(lagging.encoder_bridge_video_toolbox_probe_frames, 12);
        assert_eq!(lagging.encoder_bridge_video_toolbox_probe_bytes, 4096);
        assert_eq!(lagging.encoder_bridge_video_toolbox_probe_errors, 1);
        assert_eq!(lagging.encoder_bridge_video_toolbox_output_frames, 10);
        assert_eq!(lagging.encoder_bridge_video_toolbox_output_bytes, 8192);
        assert_eq!(
            lagging.encoder_bridge_video_toolbox_output_encode_ms,
            Some(43)
        );
        assert_eq!(lagging.recording_output_width, Some(3840));
        assert_eq!(lagging.recording_output_height, Some(2160));
        assert_eq!(lagging.recording_output_fps, Some(30));
        assert_eq!(lagging.recording_output_bitrate_kbps, Some(30_000));
        assert_eq!(lagging.stream_output_width, Some(1920));
        assert_eq!(lagging.stream_output_height, Some(1080));
        assert_eq!(lagging.stream_output_fps, Some(30));
        assert_eq!(lagging.stream_output_bitrate_kbps, Some(6000));
        assert_eq!(
            lagging.encoder_bridge_active_video_toolbox_output_encoders,
            2
        );
        assert_eq!(
            lagging.encoder_bridge_recording_video_toolbox_output_frames,
            10
        );
        assert_eq!(
            lagging.encoder_bridge_recording_video_toolbox_output_bytes,
            8192
        );
        assert_eq!(lagging.encoder_bridge_stream_video_toolbox_output_frames, 8);
        assert_eq!(
            lagging.encoder_bridge_stream_video_toolbox_output_bytes,
            4096
        );
        assert!(lagging.encoder_bridge_separate_output_encoders_active);
        assert_eq!(
            lagging.encoder_bridge_raw_video_fifo_write_p95_ms,
            Some(11.0)
        );
        assert_eq!(lagging.encoder_bridge_deadline_lag_p95_ms, Some(4.0));
        assert_eq!(lagging.encoder_bridge_deadline_lag_max_ms, Some(9.0));
        assert_eq!(
            lagging.encoder_bridge_video_toolbox_fifo_enqueue_p95_ms,
            Some(7.0)
        );
        assert_eq!(
            lagging.encoder_bridge_video_toolbox_fifo_enqueue_max_ms,
            Some(14.0)
        );
        assert_eq!(lagging.encoder_bridge_writer_sleep_p95_ms, Some(8.0));
        assert_eq!(lagging.encoder_bridge_writer_active_p95_ms, Some(4.0));
        assert_eq!(lagging.encoder_bridge_late_deadline_ticks, 7);
        assert_eq!(lagging.encoder_bridge_recording_input_fps, Some(29.0));
        assert_eq!(lagging.encoder_bridge_stream_input_fps, Some(28.0));
        assert_eq!(
            lagging.encoder_bridge_recording_writer_loop_p95_ms,
            Some(12.0)
        );
        assert_eq!(lagging.encoder_bridge_stream_writer_loop_p95_ms, Some(16.0));
        assert_eq!(
            lagging.encoder_bridge_recording_writer_active_p95_ms,
            Some(4.0)
        );
        assert_eq!(
            lagging.encoder_bridge_stream_writer_active_p95_ms,
            Some(6.0)
        );
        assert_eq!(
            lagging.encoder_bridge_recording_video_toolbox_fifo_enqueue_p95_ms,
            Some(7.0)
        );
        assert_eq!(
            lagging.encoder_bridge_stream_video_toolbox_fifo_enqueue_p95_ms,
            Some(9.0)
        );
        assert_eq!(
            lagging.encoder_bridge_recording_video_toolbox_fifo_enqueue_max_ms,
            Some(14.0)
        );
        assert_eq!(
            lagging.encoder_bridge_stream_video_toolbox_fifo_enqueue_max_ms,
            Some(18.0)
        );
        let wire = serde_json::to_value(&lagging).expect("serialize diagnostics");
        assert_eq!(wire["encoderBridgeRawVideoFifoWriteP95Ms"], 11.0);
        assert_eq!(lagging.bottleneck, DiagnosticBottleneck::Encoder);
    }

    #[test]
    fn websocket_transport_snapshot_is_applied_without_resource_sampling() {
        let snapshot = crate::protocol::WebSocketTransportDiagnosticStats {
            reliable_response_queue: crate::protocol::WebSocketQueueDiagnosticStats {
                current_depth: 3,
                max_depth: 8,
                oldest_age_ms: Some(42),
                coalesced_count: 0,
                evicted_or_dropped_count: 1,
            },
            incoming_command_queue: crate::protocol::WebSocketQueueDiagnosticStats {
                current_depth: 2,
                max_depth: 5,
                oldest_age_ms: Some(21),
                coalesced_count: 0,
                evicted_or_dropped_count: 0,
            },
            coalesced_telemetry_queue: crate::protocol::WebSocketQueueDiagnosticStats {
                current_depth: 1,
                max_depth: 4,
                oldest_age_ms: Some(7),
                coalesced_count: 11,
                evicted_or_dropped_count: 2,
            },
            command_lanes: std::collections::BTreeMap::new(),
            slow_pressure_disconnect_count: 6,
        };

        let stats = apply_websocket_transport_stats(idle_diagnostics(), snapshot.clone());

        assert_eq!(stats.websocket_transport, snapshot);
    }
}

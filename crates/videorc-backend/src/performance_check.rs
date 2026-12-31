//! Performance check: short synthetic recordings through the real recording
//! pipeline, walked down a resolution ladder until one holds with headroom.
//! The first rung that passes becomes the recommended output for this machine.
//!
//! Origin: support bundle 20260920-160103Z — an Intel UHD 600 was handed the
//! 2560x1440 default, encoded at 0.28x realtime and lost every recording. The
//! backend knew the machine was failing only once the take was already ruined;
//! this measures it before the first real recording.
//!
//! This file holds the pure parts (ladder, scoring, recommendation). The
//! runner that drives real sessions lives below them.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

use crate::capture_interruption::CaptureAdmissionBlocker;
use crate::protocol::{
    CompositorBackend, DiagnosticStats, EncodeBackend, OutputSettings, PerformanceCheckProgress,
    PerformanceCheckResult, PerformanceCheckRunParams, PerformanceCheckRung,
    PerformanceCheckRungVerdict, PerformanceCheckState, RecordingState, RtmpPreset, RtmpSettings,
    SessionPurpose, SourceSelection, StartSessionParams, VideoPreset, VideoSettings,
};
use crate::state::AppState;
use crate::storage::Database;

/// Frozen scoring budgets. The benchmark has no screen/camera capture cost, so
/// "barely realtime" must fail: a real session on the same machine is heavier.
/// Calibration record: docs/acceptance/performance-check-calibration.md.
/// FFmpeg reports speed since process start, so over a ~5 s rung the startup
/// latency alone reads as 0.99 on a machine with ample headroom (measured:
/// 0.992 on Apple silicon + VideoToolbox). 0.95 keeps that from flaking;
/// delivered fps, pipe backpressure and drain time catch real slowness.
pub(crate) const MIN_ENCODER_SPEED: f64 = 0.95;
pub(crate) const MIN_DELIVERED_FPS_RATIO: f64 = 0.95;
pub(crate) const MAX_STALLED_FRAME_RATIO: f64 = 0.02;
/// Oldest frame waiting for the encoder. Healthy: ~50 ms. UHD 600 bundle: 12 s.
pub(crate) const MAX_QUEUE_FRAME_AGE_MS: u64 = 500;
pub(crate) const MAX_WRITER_ACTIVE_FRAME_BUDGET_RATIO: f64 = 0.60;
pub(crate) const MAX_TICK_GAP_FRAME_BUDGET_RATIO: f64 = 1.5;
pub(crate) const MAX_FIFO_WRITE_FRAME_BUDGET_RATIO: f64 = 1.0;
pub(crate) const MAX_DRAIN_AFTER_STOP_MS: u64 = 2_000;
/// D3D11 rung (#3117): the compose call's p95 may take at most one frame.
/// The pump composes and the writer submits on separate threads, so a
/// compose that needs a whole frame leaves the writer nothing new.
pub(crate) const MAX_D3D11_COMPOSE_FRAME_BUDGET_RATIO: f64 = 1.0;
/// Below this the machine is so far off that the next rung down is not worth
/// six seconds of the user's time either.
pub(crate) const FAST_SKIP_ENCODER_SPEED: f64 = 0.5;

/// Top-down candidates. Bitrates match the renderer's `videoPresets` table.
/// 4K60 is absent on purpose: it is experimental and records through the
/// legacy FFmpeg capture path, which this benchmark cannot measure — the check
/// never recommends it and the renderer shows it as unverified.
pub(crate) fn full_ladder() -> Vec<VideoSettings> {
    fn rung(preset: VideoPreset, width: u32, height: u32, fps: u32, kbps: u32) -> VideoSettings {
        VideoSettings {
            preset,
            width,
            height,
            fps,
            bitrate_kbps: kbps,
        }
    }
    vec![
        rung(VideoPreset::Record4k30, 3840, 2160, 30, 30_000),
        rung(VideoPreset::Tutorial1440p30, 2560, 1440, 30, 8_000),
        rung(VideoPreset::StreamSafe1080p60, 1920, 1080, 60, 6_000),
        rung(VideoPreset::Tutorial1080p30, 1920, 1080, 30, 6_000),
        rung(VideoPreset::Tutorial720p30, 1280, 720, 30, 4_000),
        // The floor (plan 090 D1). A UHD 600 class PC encoded 720p30 at 0.69x
        // real time in software; a quarter fewer pixels than that gives it
        // something it can hold, and the check a truthful recommendation.
        rung(VideoPreset::Tutorial540p30, 960, 540, 30, 2_500),
    ]
}

/// Rungs at or below the ceiling (pixels and fps). The floor rung is always
/// kept so the check can never come back without a recommendation.
pub(crate) fn ladder_under_ceiling(width: u32, height: u32, fps: u32) -> Vec<VideoSettings> {
    let ceiling_pixels = u64::from(width) * u64::from(height);
    let ladder = full_ladder();
    let floor = ladder.last().cloned();
    let mut rungs: Vec<VideoSettings> = ladder
        .into_iter()
        .filter(|rung| pixels(rung) <= ceiling_pixels && rung.fps <= fps.max(30))
        .collect();
    if rungs.is_empty()
        && let Some(floor) = floor
    {
        rungs.push(floor);
    }
    rungs
}

fn pixels(video: &VideoSettings) -> u64 {
    u64::from(video.width) * u64::from(video.height)
}

/// Plan 200 D4: the encoder work one take asks for. Hardware encoder
/// throughput divides by pixel rate (plan 158: one 4K30 session reached
/// 62 fps on an M4, three reached about 21 fps each), so the budget is the
/// sum over every encoder the take runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EncoderBudget {
    pub encoders: u32,
    pub pixels_per_second: u64,
}

impl EncoderBudget {
    /// How many single encodes of `video` this budget is worth.
    pub fn load_factor(&self, video: &VideoSettings) -> f64 {
        let single = pixels(video) * u64::from(video.fps.max(1));
        self.pixels_per_second as f64 / single.max(1) as f64
    }
}

/// The camera a check assumes for the Camera file when it knows none: a
/// 1080p webcam, fitted inside the canvas like a real take (plan 200 D2).
const ASSUMED_SEPARATE_FILE_CAMERA: (u32, u32) = (1920, 1080);

/// Plan 200 D4: Combined, plus Screen (the canvas) and Camera (its own size
/// inside the canvas) when separate files are on, plus a dedicated stream
/// encoder when one runs.
pub(crate) fn encoder_budget(
    video: &VideoSettings,
    separate_files: bool,
    camera: Option<(u32, u32)>,
    stream: Option<&VideoSettings>,
) -> EncoderBudget {
    let rate = |width: u32, height: u32, fps: u32| {
        u64::from(width) * u64::from(height) * u64::from(fps.max(1))
    };
    let canvas = rate(video.width, video.height, video.fps);
    let mut budget = EncoderBudget {
        encoders: 1,
        pixels_per_second: canvas,
    };
    if separate_files {
        let (camera_width, camera_height) = crate::source_iso::camera_leg_size(
            Some(camera.unwrap_or(ASSUMED_SEPARATE_FILE_CAMERA)),
            (video.width, video.height),
        );
        budget.encoders += 2;
        budget.pixels_per_second += canvas + rate(camera_width, camera_height, video.fps);
    }
    if let Some(stream) = stream {
        budget.encoders += 1;
        budget.pixels_per_second += rate(stream.width, stream.height, stream.fps);
    }
    budget
}

/// Plan 200 D4: a rung that passed alone but whose separate-files take would
/// ask more of the encoder than this machine has shown it can do.
pub(crate) const SEPARATE_FILES_OVER_BUDGET: &str = "separate-files-over-encoder-budget";

fn pixel_rate(video: &VideoSettings) -> u64 {
    pixels(video) * u64::from(video.fps.max(1))
}

/// Plan 200 D4: may a take at `video` with the separate files on pass? A
/// benchmark take records one encode paced to real time, so its own speed
/// never shows headroom (FFmpeg reports ~1.0x). The evidence is the ladder:
/// the highest single-encode pixel rate the machine passed is its measured
/// encoder throughput, and encoder fps at this rung is that rate divided by
/// the rung's pixels. The rung fails when that fps divided by the take's load
/// factor (Combined + Screen + Camera) is below the rung's fps.
pub(crate) fn separate_files_over_encoder_budget(
    video: &VideoSettings,
    best_single_rate: Option<u64>,
) -> bool {
    let Some(best) = best_single_rate else {
        return true;
    };
    let measured_encoder_fps = best as f64 / pixels(video).max(1) as f64;
    let load = encoder_budget(video, true, None, None).load_factor(video);
    measured_encoder_fps / load < f64::from(video.fps.max(1))
}

/// What one benchmark session measured. `None` means the pipeline never
/// published that signal, which is itself a failure for the mandatory ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RungMeasurement {
    pub started: bool,
    pub start_error: Option<String>,
    /// The start was refused because another capture session held the
    /// slot. That measures the studio, not the machine.
    pub studio_busy: bool,
    pub target_fps: u32,
    pub encoder_speed: Option<f64>,
    pub delivered_fps: Option<f64>,
    /// Frames the bridge skipped before encode, dropped, or had to repeat
    /// because no fresh frame arrived, during the measured window.
    pub stalled_frames: u64,
    pub queue_oldest_frame_age_ms: Option<u64>,
    pub writer_active_p95_ms: Option<f64>,
    pub tick_gap_p95_ms: Option<f64>,
    pub fifo_write_p95_ms: Option<f64>,
    pub drain_after_stop_ms: Option<u64>,
    pub finalized_cleanly: bool,
}

/// Bounded, renderer-safe reason codes; empty means the rung passed.
/// Test helper — production scoring goes through `score_rung_for_backend`.
#[cfg(test)]
pub(crate) fn score_rung(measurement: &RungMeasurement) -> Vec<String> {
    score_rung_for_backend(measurement, None)
}

/// OpenH264 on hard synthetic content reports far-below-realtime `speed=`
/// (ogre Omarchy 2026-09-28: ~0.08 at 720p30) while the same machine already
/// records 1080p through the real Record path. FFmpeg speed, delivered fps
/// and skip-frames are therefore not capability evidence for that backend;
/// start, finalize, queue, pipe and drain still catch the UHD 600 shape.
pub(crate) fn score_rung_for_backend(
    measurement: &RungMeasurement,
    encode_backend: Option<EncodeBackend>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if !measurement.started {
        reasons.push("did-not-start".to_string());
        return reasons;
    }
    let openh264_synthetic = encode_backend == Some(EncodeBackend::SoftwareOpenH264);
    let frame_budget_ms = 1_000.0 / f64::from(measurement.target_fps.max(1));
    if !openh264_synthetic {
        match measurement.encoder_speed {
            Some(speed) if speed >= MIN_ENCODER_SPEED => {}
            Some(_) => reasons.push("encoder-below-realtime".to_string()),
            None => reasons.push("encoder-speed-unmeasured".to_string()),
        }
        match measurement.delivered_fps {
            Some(fps) if fps >= f64::from(measurement.target_fps) * MIN_DELIVERED_FPS_RATIO => {}
            Some(_) => reasons.push("frame-rate-below-target".to_string()),
            None => reasons.push("frame-rate-unmeasured".to_string()),
        }
        let expected_frames = f64::from(measurement.target_fps) * RUNG_MEASURE.as_secs_f64();
        if measurement.stalled_frames as f64 > expected_frames * MAX_STALLED_FRAME_RATIO {
            reasons.push("frames-skipped-or-repeated".to_string());
        }
    }
    if measurement
        .queue_oldest_frame_age_ms
        .is_some_and(|ms| ms > MAX_QUEUE_FRAME_AGE_MS)
    {
        reasons.push("encoder-queue-backlog".to_string());
    }
    if measurement
        .writer_active_p95_ms
        .is_some_and(|ms| ms > frame_budget_ms * MAX_WRITER_ACTIVE_FRAME_BUDGET_RATIO)
    {
        reasons.push("encoder-input-no-headroom".to_string());
    }
    if measurement
        .tick_gap_p95_ms
        .is_some_and(|ms| ms > frame_budget_ms * MAX_TICK_GAP_FRAME_BUDGET_RATIO)
    {
        reasons.push("compositor-cadence-unsteady".to_string());
    }
    if measurement
        .fifo_write_p95_ms
        .is_some_and(|ms| ms > frame_budget_ms * MAX_FIFO_WRITE_FRAME_BUDGET_RATIO)
    {
        reasons.push("encoder-pipe-backpressure".to_string());
    }
    if measurement
        .drain_after_stop_ms
        .is_some_and(|ms| ms > MAX_DRAIN_AFTER_STOP_MS)
    {
        reasons.push("slow-drain-after-stop".to_string());
    }
    if !measurement.finalized_cleanly {
        reasons.push("did-not-finalize".to_string());
    }
    reasons
}

/// Issue #3117: what a rung measured on the D3D11 path
/// (`windows_d3d11_session::benchmark`). Platform-neutral so its scoring is
/// tested everywhere.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct D3d11RungMeasurement {
    pub started: bool,
    pub start_error: Option<String>,
    pub target_fps: u32,
    /// Frames the encoder returned per second over the measured window.
    pub encoded_fps: Option<f64>,
    /// Output slots with nothing sent: no composed frame in time, no NV12
    /// texture to compose into, or the encoder's credit not back within a
    /// frame. The Iris Xe take lost 1,026 slots this way.
    pub skipped_frames: u64,
    /// Ticks the compositor gave up to pool or queue pressure. Logged only:
    /// such a tick leaves its output slot empty, and that slot is already one
    /// of `skipped_frames` (#3117 review: counting both made one pool
    /// exhaustion two misses).
    pub compose_pressure_skips: u64,
    /// The compose call's own time, p95: upload, scene and NV12 passes queued.
    pub compose_p95_ms: Option<f64>,
    pub drain_after_stop_ms: Option<u64>,
    pub finalized_cleanly: bool,
    /// A failure that ended the rung early.
    pub error: Option<String>,
    /// Display frames the rung captured over the measured window, as a take
    /// does (#3117: the load the first rung left out). Logged only: a still
    /// desktop gives few, and that is the take's load too.
    pub captured_frames: u64,
    /// Preview frames read back to the CPU over the measured window, as the
    /// GPUI Preview reads a take's. None fails the rung (#3117 review): the
    /// media thread logs a failed copy or map and drops its staging, and a
    /// rung that read nothing back did not carry the take's Preview load.
    pub preview_read_back_frames: u64,
}

/// The D3D11 rung's verdict, with the CPU rung's codes where the meaning is
/// the same. Bounded and renderer-safe; empty means the rung passed.
pub(crate) fn score_d3d11_rung(measurement: &D3d11RungMeasurement) -> Vec<String> {
    let mut reasons = Vec::new();
    if !measurement.started {
        reasons.push("did-not-start".to_string());
        return reasons;
    }
    let frame_budget_ms = 1_000.0 / f64::from(measurement.target_fps.max(1));
    match measurement.encoded_fps {
        Some(fps) if fps >= f64::from(measurement.target_fps) * MIN_DELIVERED_FPS_RATIO => {}
        Some(_) => reasons.push("frame-rate-below-target".to_string()),
        None => reasons.push("frame-rate-unmeasured".to_string()),
    }
    if measurement.preview_read_back_frames == 0 {
        reasons.push("preview-read-back-unmeasured".to_string());
    }
    let expected_frames = f64::from(measurement.target_fps) * RUNG_MEASURE.as_secs_f64();
    if measurement.skipped_frames as f64 > expected_frames * MAX_STALLED_FRAME_RATIO {
        reasons.push("frames-skipped-or-repeated".to_string());
    }
    if measurement
        .compose_p95_ms
        .is_some_and(|ms| ms > frame_budget_ms * MAX_D3D11_COMPOSE_FRAME_BUDGET_RATIO)
    {
        reasons.push("gpu-compose-no-headroom".to_string());
    }
    if measurement
        .drain_after_stop_ms
        .is_some_and(|ms| ms > MAX_DRAIN_AFTER_STOP_MS)
    {
        reasons.push("slow-drain-after-stop".to_string());
    }
    if !measurement.finalized_cleanly {
        reasons.push("did-not-finalize".to_string());
    }
    reasons
}

/// FFmpeg reports its output clock every `-stats_period` (0.5 s). Waiting for
/// the value to change pins it to a wall time within one poll.
const MEDIA_TICK_POLL: Duration = Duration::from_millis(20);
/// Longer than any progress period. A clock that does not move in this long
/// is a stalled encoder; its last value is returned so the pace reads low.
const MEDIA_TICK_WAIT: Duration = Duration::from_millis(1_500);
/// Shorter windows are not worth a verdict; the cumulative speed is kept.
const MIN_MEDIA_PACE_WINDOW: Duration = Duration::from_secs(2);

/// The wall time at which the session's FFmpeg output clock next advances,
/// with its value in microseconds. `None` when FFmpeg reports no clock.
async fn next_media_tick(
    state: &AppState,
    clock: &crate::recording::FfmpegProgressBeacon,
) -> Option<(Instant, u64)> {
    let previous = clock.media_micros();
    let deadline = Instant::now() + MEDIA_TICK_WAIT;
    while Instant::now() < deadline && !state.performance_check.cancelled() {
        tokio::time::sleep(MEDIA_TICK_POLL).await;
        let current = clock.media_micros();
        if current != previous {
            return Some((Instant::now(), current));
        }
    }
    (previous > 0).then(|| (Instant::now(), previous))
}

/// Media seconds the encoder produced per wall second between two progress
/// reports.
///
/// The performance check scored FFmpeg's cumulative `speed=`, which carries
/// the encoder's start into every reading: ogre's VAAPI encoder starts ~0.3 s
/// behind, so 720p30 and 540p30 read 0.933-0.941 at the end of a 5.5 s rung
/// while 30.0 fps went through with no stalls (Omarchy 2026-10-26) and the
/// check said nothing held steady. Over a window after the warm-up the start
/// drops out.
pub(crate) fn encoder_media_pace(
    window: Duration,
    start_micros: u64,
    end_micros: u64,
) -> Option<f64> {
    if window < MIN_MEDIA_PACE_WINDOW || start_micros == 0 {
        return None;
    }
    Some(end_micros.saturating_sub(start_micros) as f64 / 1_000_000.0 / window.as_secs_f64())
}

/// A failing rung this far below realtime also rules out the next one down.
pub(crate) fn should_fast_skip_next(measurement: &RungMeasurement) -> bool {
    should_fast_skip_next_on(measurement, cfg!(target_os = "linux"))
}

/// Linux never fast-skips: ogre's VAAPI D128 soft-failed 1440p and skipped
/// 1080p, while acceptance Record→file at 1080p already passed on that box.
pub(crate) fn should_fast_skip_next_on(measurement: &RungMeasurement, linux: bool) -> bool {
    !linux
        && measurement.started
        && measurement
            .encoder_speed
            .is_some_and(|speed| speed < FAST_SKIP_ENCODER_SPEED)
}

/// Start refusals that mean another session owns the capture slot. The
/// check was started from an idle studio, so this is a collision (a Record
/// click, a renderer preview start), never a property of the machine.
pub(crate) fn start_error_means_busy_studio(message: &str) -> bool {
    [
        CaptureAdmissionBlocker::SessionStarting.to_string(),
        CaptureAdmissionBlocker::CaptureActive.to_string(),
        CaptureAdmissionBlocker::InterruptionInProgress.to_string(),
        "A capture session is already running".to_string(),
    ]
    .iter()
    .any(|busy| message.contains(busy.as_str()))
}

/// First passing rung wins; with none, the floor is recommended. `below_floor`
/// is only true when that floor was actually measured and failed — a skipped
/// floor (budget ran out, cancelled mid-ladder) must not be reported as
/// "this computer cannot hold 720p". Linux first-rung VAAPI probing can eat
/// most of `TOTAL_BUDGET` before 720p is reached.
pub(crate) fn recommend(rungs: &[PerformanceCheckRung]) -> Option<(VideoSettings, bool)> {
    if let Some(passed) = rungs
        .iter()
        .find(|rung| take_verdict(rung) == PerformanceCheckRungVerdict::Passed)
    {
        return Some((passed.video.clone(), false));
    }
    rungs.last().map(|floor| {
        (
            floor.video.clone(),
            take_verdict(floor) == PerformanceCheckRungVerdict::Failed,
        )
    })
}

/// #3117 review: what a take at this rung would get. Where the D3D11 path
/// was measured (a take with a monitor composes on it), its verdict; else
/// the CPU compositor's, which is the rung's own.
pub(crate) fn take_verdict(rung: &PerformanceCheckRung) -> PerformanceCheckRungVerdict {
    rung.d3d11
        .as_ref()
        .map_or(rung.verdict, |d3d11| d3d11.verdict)
}

/// Remaining rungs after a pass are omitted. Fast-skip and the total wall
/// budget may drop mid-ladder rungs, but never a protected one: the check
/// must measure 720p before it is allowed to say the machine cannot hold it.
pub(crate) fn should_skip_rung(
    already_passed: bool,
    skip_next: bool,
    over_budget: bool,
    is_protected: bool,
) -> bool {
    already_passed || ((skip_next || over_budget) && !is_protected)
}

/// What the ladder does with its next rung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RungPlan {
    /// Both ladders ended above it: left out of the result.
    Omit,
    /// The CPU session, then the D3D11 path where a take would compose on it.
    Measure,
    /// Dropped: the wall budget ran out, or the fast-skip with the take's
    /// verdict already in.
    Skip,
    /// The fast-skip dropped the CPU session while the take's verdict is
    /// still open. A take that composes on D3D11 here is still measured.
    SkipCpuOnly,
}

/// [`should_skip_rung`] over both ladders. #3117 review: the fast-skip is
/// the CPU compositor's evidence (its encoder ran far below realtime one
/// rung up), so alone it never drops the take's D3D11 rung. A 4K rung that
/// failed on both paths used to skip 1440p whole and recommend 1080p
/// without measuring a take at 1440p. The wall budget still drops both.
pub(crate) fn plan_rung(
    cpu_passed: bool,
    take_passed: bool,
    skip_next: bool,
    over_budget: bool,
    is_protected: bool,
) -> RungPlan {
    let both_passed = cpu_passed && take_passed;
    if !should_skip_rung(both_passed, skip_next, over_budget, is_protected) {
        return RungPlan::Measure;
    }
    if both_passed {
        RungPlan::Omit
    } else if take_passed || over_budget {
        RungPlan::Skip
    } else {
        RungPlan::SkipCpuOnly
    }
}

/// The floor, and 720p. Since the 540p rung (plan 090) 720p is no longer the
/// floor, and slow failing 1440p/1080p rungs on a software encoder spent the
/// whole budget, so the check said "Use 540p" about a 720p it never measured
/// (Linux plan 0013).
pub(crate) fn is_protected_rung(video: &VideoSettings, is_floor: bool) -> bool {
    is_floor || (video.width == 1280 && video.height == 720)
}

const RESULT_SETTING_KEY: &str = "performance_check_result";
const ATTEMPTS_SETTING_KEY: &str = "performance_check_attempts";
/// A check the app starts by itself is not started again after this many that
/// never came back: whatever ended the engine then would end it at every
/// launch.
const LOST_ATTEMPTS_LIMIT: u32 = 3;
/// How long the note that a check made way leaves the start it made way for
/// to arrive. It is stored once no start is on its way: on a slow disk that
/// start would wait for this write too.
const MADE_WAY_NOTE_DELAY: Duration = Duration::from_secs(1);
const CAPABILITY_KEY_VERSION: &str = "performance-check-v3";
/// The key shape before plan 212. It hashed the desktop app version and the
/// crate version, so every update made the verdict stale and re-ran the
/// check (noise in the Preview, 8 s after launch). Kept only to recognise a
/// stored v2 row written by this same machine.
const CAPABILITY_KEY_V2_VERSION: &str = "performance-check-v2";
/// What a rung measures, as a version. An app update never re-measures a
/// machine (plan 212 D1). Bump this constant only when an encode change
/// alters what a rung measures (a new encoder path, a different ladder,
/// another frame budget), and every stored verdict re-measures once.
///
/// Windows 2 (#3117): a rung is measured on the D3D11 path a take with a
/// monitor uses, so a Windows verdict from the CPU rung alone re-measures.
pub const PERFORMANCE_CHECK_PIPELINE_VERSION: u32 = if cfg!(target_os = "windows") { 2 } else { 1 };
const DESKTOP_APP_VERSION_ENV: &str = "VIDEORC_APP_VERSION";
const RUNG_WARMUP: Duration = Duration::from_millis(1_500);
const RUNG_MEASURE: Duration = Duration::from_secs(4);
const RUNG_START_TIMEOUT: Duration = Duration::from_secs(15);
/// How soon a running check hears that a recording wants to start.
const CANCEL_POLL: Duration = Duration::from_millis(25);
const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
const TOTAL_BUDGET: Duration = Duration::from_secs(45);
const YIELD_TO_CAPTURE_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a rung that is still starting may finish that start once the
/// check is cancelled. An ordinary computer is through in time, and a start
/// that ended by itself leaves less behind than one cut off. Well inside [`YIELD_TO_CAPTURE_TIMEOUT`]: the
/// rung's clean-up has to fit there too.
const CANCELLED_RUNG_START_GRACE: Duration = Duration::from_secs(3);
/// How long the check waits for what a cut-off start leaves behind. Far more
/// than it takes; it only keeps a wedged driver from holding the check up.
const CUT_OFF_START_CLEANUP: Duration = Duration::from_secs(20);
/// The cut-off start's failed status is held back where it is delivered, not
/// where it is sent ([`SUPPRESSED_EVENTS`]): the check outlives the delivery.
const CUT_OFF_STATUS_DELIVERY: Duration = Duration::from_millis(250);

/// Events a benchmark session emits that must never reach a client: the
/// renderer would flip to "Recording", toast health warnings and patch Library
/// rows for a session the user never started. Filtered at the WebSocket relay,
/// not at `emit_event` — `stop_recording` itself waits on `recording.status`.
const SUPPRESSED_EVENTS: [&str; 6] = [
    "recording.status",
    "recording.finalization",
    "health.event",
    "session.log",
    "diagnostics.stats",
    "audio.levels",
];

#[derive(Debug, Default)]
pub struct PerformanceCheckRuntime {
    host_busy: AtomicBool,
    /// [`CHECK_IDLE`], [`CHECK_RUNNING`] or [`CHECK_CANCELLED`]: one value,
    /// so a cancel that comes as a check ends can never stay behind and end
    /// the next one.
    phase: AtomicU8,
    /// Sessions of the user's between their start's first line and its
    /// answer ([`UserStart`]).
    user_starts: AtomicU32,
    /// The test recordings of this app run, the newest last
    /// ([`Self::made_session`]).
    sessions: Mutex<VecDeque<String>>,
}

/// Far more than one check starts. What a cut-off start leaves behind ends
/// long before that many came after it.
const REMEMBERED_SESSIONS: usize = 64;

/// A start of the user's is on its way: no check begins until it is dropped.
/// Without it a check nobody asked for could begin after the start had made
/// sure that none runs, and take the capture slot from under it.
pub(crate) struct UserStart(AppState);

impl UserStart {
    pub(crate) fn new(state: &AppState) -> Self {
        state
            .performance_check
            .user_starts
            .fetch_add(1, Ordering::SeqCst);
        Self(state.clone())
    }
}

impl Drop for UserStart {
    fn drop(&mut self) {
        self.0
            .performance_check
            .user_starts
            .fetch_sub(1, Ordering::SeqCst);
    }
}

/// What is stored about the checks that ran here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Attempts {
    /// One ran to its end, with a verdict or without.
    finished: bool,
    /// Started and never heard of again: the app was closed, or the engine
    /// ended. One that made way for a recording is taken off again.
    lost: u32,
}

impl Attempts {
    fn read(state: &AppState) -> Self {
        match state.database.load_setting::<Self>(ATTEMPTS_SETTING_KEY) {
            Ok(stored) => stored.unwrap_or_default(),
            // Not known is not "never": no check starts by itself on that.
            Err(_) => Self {
                finished: true,
                lost: 0,
            },
        }
    }

    fn store(self, state: &AppState) {
        if let Err(error) = state.database.save_setting(ATTEMPTS_SETTING_KEY, &self) {
            tracing::warn!("Could not store the performance check's attempts: {error:#}");
        }
    }
}

/// A rung met a session of the user's: nothing was measured.
#[derive(Debug)]
struct StudioBecameBusy(String);

impl std::fmt::Display for StudioBecameBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the studio became busy ({}); no verdict recorded",
            self.0
        )
    }
}

impl std::error::Error for StudioBecameBusy {}

const CHECK_IDLE: u8 = 0;
const CHECK_RUNNING: u8 = 1;
/// Still running, and asked to end.
const CHECK_CANCELLED: u8 = 2;
/// Ended for a recording, which is not stored yet ([`run_counted`]): nothing
/// runs, and the next check begins only after that.
const CHECK_NOTING: u8 = 3;

impl PerformanceCheckRuntime {
    /// False when a check runs already or was not noted yet, or a start of
    /// the user's is on its way. Either this sees that start, or the start sees this check
    /// running and ends it: both write first and read second.
    fn begin(&self) -> bool {
        if self
            .phase
            .compare_exchange(
                CHECK_IDLE,
                CHECK_RUNNING,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }
        if self.user_starts.load(Ordering::SeqCst) > 0 {
            self.phase.store(CHECK_IDLE, Ordering::SeqCst);
            return false;
        }
        true
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.phase.load(Ordering::SeqCst),
            CHECK_RUNNING | CHECK_CANCELLED
        )
    }

    pub fn suppresses_event(&self, event: &str) -> bool {
        self.is_running() && SUPPRESSED_EVENTS.contains(&event)
    }

    /// Asks a running check to end. Nothing to do when none runs.
    pub fn request_cancel(&self) {
        let _ = self.phase.compare_exchange(
            CHECK_RUNNING,
            CHECK_CANCELLED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    /// A recording is about to start: a running check is asked to end. True
    /// while it has not ended yet.
    pub(crate) fn makes_way(&self) -> bool {
        self.request_cancel();
        self.is_running()
    }

    fn cancelled(&self) -> bool {
        self.phase.load(Ordering::Acquire) == CHECK_CANCELLED
    }

    /// Whether a check of this app run started `session_id`, also after its
    /// row is gone.
    pub(crate) fn made_session(&self, session_id: &str) -> bool {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.iter().any(|id| id == session_id)
    }
}

/// `session_id` is a check's test recording: hidden from the Library, and
/// never worth a recovery file ([`PerformanceCheckRuntime::made_session`]).
pub(crate) fn adopt_session(state: &AppState, session_id: &str) -> Result<()> {
    {
        let mut sessions = state
            .performance_check
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if sessions.len() == REMEMBERED_SESSIONS {
            sessions.pop_front();
        }
        sessions.push_back(session_id.to_string());
    }
    state.database.mark_session_performance_check(session_id)
}

/// Removes the recovery files that checks up to 0.40.6 left behind: a test
/// recording whose cut-off start ended after its row was gone wrote one, and
/// every launch tried it in vain. Nothing in the file says "check", so one
/// goes only when all of this holds, and stays otherwise:
///
/// - It is a failed start that names no file, so no recording hangs on it.
/// - Its Library row is gone, so it could never be applied.
/// - It ended while the check whose result is stored ran. No recording of
///   the user's runs then: one that wants to start ends the check, which
///   then stores no result.
pub fn discard_left_recovery_files(database: &Database) -> Result<usize> {
    let Some(ran) = database
        .load_setting::<serde_json::Value>(RESULT_SETTING_KEY)?
        .as_ref()
        .and_then(check_ran)
    else {
        return Ok(0);
    };
    database.discard_session_finalization_recoveries_without_row(|left| {
        left.status == "failed"
            && !left.names_a_file()
            && left
                .ended_at
                .as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .is_some_and(|at| ran.contains(&at.to_utc()))
    })
}

/// From when to when the check of a stored result ran.
fn check_ran(
    result: &serde_json::Value,
) -> Option<std::ops::RangeInclusive<chrono::DateTime<chrono::Utc>>> {
    let ended = chrono::DateTime::parse_from_rfc3339(result.get("checkedAt")?.as_str()?)
        .ok()?
        .to_utc();
    let took = i64::try_from(result.get("durationMs")?.as_u64()?).ok()?;
    let began = ended.checked_sub_signed(chrono::TimeDelta::try_milliseconds(took)?)?;
    Some(began..=ended)
}

struct RunningGuard<'a>(&'a PerformanceCheckRuntime);

/// A check that runs until the guard drops, for other modules' tests.
#[cfg(test)]
pub(crate) fn test_running(state: &AppState) -> impl Drop + '_ {
    assert!(state.performance_check.begin());
    RunningGuard(&state.performance_check)
}

#[cfg(test)]
pub(crate) fn test_cancelled(state: &AppState) -> bool {
    state.performance_check.cancelled()
}

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        // One that still has to be noted keeps the slot.
        if self.0.is_running() {
            self.0.phase.store(CHECK_IDLE, Ordering::SeqCst);
        }
    }
}

/// Desktop version when Electron set it; otherwise the backend crate version.
/// Recorded on every verdict (`app_version`) and sent as the User-Agent. The
/// v2 key hashed it too, which is why a v2 row is re-hashed with its own
/// `app_version` in `stored_result_is_stale`.
pub(crate) fn desktop_app_version() -> String {
    app_version_or_crate(std::env::var(DESKTOP_APP_VERSION_ENV).ok().as_deref())
}

/// The `User-Agent` every backend HTTP client sends: the desktop app's own
/// version, not the backend crate's (release test 146, plan 0008: every
/// request said `Videorc-Desktop/0.9.0` on 0.9.146).
pub(crate) fn desktop_user_agent() -> String {
    desktop_user_agent_for(std::env::var(DESKTOP_APP_VERSION_ENV).ok().as_deref())
}

fn desktop_user_agent_for(app_version: Option<&str>) -> String {
    format!("Videorc-Desktop/{}", app_version_or_crate(app_version))
}

fn app_version_or_crate(app_version: Option<&str>) -> String {
    app_version
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Names the machine a verdict belongs to: the OS, the architecture, the
/// graphics identity and the measuring pipeline's version. A new GPU, driver
/// or OS makes the stored result stale instead of silently trusting it. An
/// app update does not (plan 212 D1): the check runs once per machine.
pub(crate) fn capability_key() -> String {
    capability_key_from(
        std::env::consts::OS,
        std::env::consts::ARCH,
        &current_graphics_identity(),
        PERFORMANCE_CHECK_PIPELINE_VERSION,
    )
}

fn current_graphics_identity() -> String {
    graphics_identity_for_encoder_preference(
        &crate::recording::graphics_adapter_driver_identity(),
        crate::recording::windows_h264_encoder_preference().0,
    )
}

/// A result measured on one raw-path encoder must not answer for another
/// (plan 090 C6): choosing Quick Sync or software re-measures the machine.
/// The default leaves the material untouched, so no existing result goes
/// stale just because this build knows about the preference.
pub(crate) fn graphics_identity_for_encoder_preference(
    identity: &str,
    preference: crate::protocol::WindowsH264EncoderPreference,
) -> String {
    match preference {
        crate::protocol::WindowsH264EncoderPreference::Auto => identity.to_string(),
        chosen => format!(
            "{identity};h264-encoder={}",
            crate::recording::windows_h264_encoder_preference_label(chosen)
        ),
    }
}

pub(crate) fn capability_key_from(
    os: &str,
    arch: &str,
    graphics_identity: &str,
    pipeline_version: u32,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CAPABILITY_KEY_VERSION);
    hasher.update(os);
    hasher.update(arch);
    hasher.update(graphics_identity);
    hasher.update(pipeline_version.to_string());
    format!("{CAPABILITY_KEY_VERSION}:{:x}", hasher.finalize())
}

/// The v2 hasher, byte for byte, so a row written before plan 212 can be
/// recognised as this machine's own. Never used to write a new key.
fn capability_key_v2_from(
    os: &str,
    arch: &str,
    graphics_identity: &str,
    app_version: &str,
    backend_crate_version: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CAPABILITY_KEY_V2_VERSION);
    hasher.update(os);
    hasher.update(arch);
    hasher.update(graphics_identity);
    hasher.update(app_version);
    hasher.update(backend_crate_version);
    format!("{CAPABILITY_KEY_V2_VERSION}:{:x}", hasher.finalize())
}

/// A stored verdict is stale when it was measured on another machine, by
/// another pipeline, or never really measured at all:
///
/// - A v3 row is stale when its key differs from today's v3 key (a new GPU,
///   driver or OS, or a `PERFORMANCE_CHECK_PIPELINE_VERSION` bump).
/// - A v2 row (written before plan 212) measured pipeline 1, so it is stale
///   wherever the pipeline version moved on (Windows, #3117). Elsewhere it is
///   NOT stale when re-hashing it the v2 way, with the row's own `app_version` and today's OS, arch and
///   graphics identity, reproduces its key: the same machine, so an update
///   keeps its verdict. The crate version in that hash is today's
///   `CARGO_PKG_VERSION`; it rarely moves, and when it does, every v2 row
///   re-measures once, which is acceptable.
/// - v1 keys match neither hasher, and Linux `belowFloor` rows whose every
///   measured rung is `did-not-start` are a failed ladder, not a machine
///   class. `run_ladder` no longer saves a ladder where nothing started, so
///   only rows written before that rule can match.
pub(crate) fn stored_result_is_stale(result: &PerformanceCheckResult) -> bool {
    stored_result_is_stale_for(
        result,
        std::env::consts::OS,
        std::env::consts::ARCH,
        &current_graphics_identity(),
        PERFORMANCE_CHECK_PIPELINE_VERSION,
    )
}

fn stored_result_is_stale_for(
    result: &PerformanceCheckResult,
    os: &str,
    arch: &str,
    graphics_identity: &str,
    pipeline_version: u32,
) -> bool {
    if linux_did_not_start_below_floor(result) {
        return true;
    }
    let expected = if result
        .capability_key
        .starts_with(&format!("{CAPABILITY_KEY_V2_VERSION}:"))
    {
        // #3117 review: a v2 row predates the pipeline version; it measured
        // pipeline 1 (the CPU compositor only). Once this platform's
        // pipeline moved on (Windows' D3D11 rung), it is stale too.
        if pipeline_version != 1 {
            return true;
        }
        capability_key_v2_from(
            os,
            arch,
            graphics_identity,
            &result.app_version,
            env!("CARGO_PKG_VERSION"),
        )
    } else {
        capability_key_from(os, arch, graphics_identity, pipeline_version)
    };
    result.capability_key != expected
}

pub(crate) fn linux_did_not_start_below_floor(result: &PerformanceCheckResult) -> bool {
    if std::env::consts::OS != "linux"
        || !result.below_floor
        || !result.capability_key.starts_with("performance-check-v1:")
    {
        return false;
    }
    let measured: Vec<_> = result
        .rungs
        .iter()
        .filter(|rung| rung.verdict != PerformanceCheckRungVerdict::Skipped)
        .collect();
    !measured.is_empty()
        && measured.iter().all(|rung| {
            rung.verdict == PerformanceCheckRungVerdict::Failed
                && rung.reasons.iter().any(|reason| reason == "did-not-start")
        })
}

fn benchmark_directory() -> PathBuf {
    crate::storage::default_database_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PerformanceChecks")
}

/// A real session start cancels a running check and waits for its benchmark
/// session to leave the capture slot. Bounded: a wedged check must never hold
/// a recording hostage — past the deadline the start proceeds and reports the
/// conflict itself. The native app has cancelled it before, at the press
/// (`session_start_readiness`), and waits longer.
pub async fn yield_to_capture(state: &AppState) {
    let deadline = Instant::now() + YIELD_TO_CAPTURE_TIMEOUT;
    while state.performance_check.makes_way() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Whether a check nobody asked for may start: nothing of the user's runs or
/// finishes, and the computer has room. The Clips ring steps aside for it.
fn has_room_for_a_check(
    state: &AppState,
    pressure: Option<crate::host_pressure::HostPressureSample>,
) -> bool {
    let Ok(recording) = state.recording.try_lock() else {
        return false;
    };
    let capture_free = match recording.as_ref() {
        Some(active) => active.replay_only,
        None => !state.capture_interruption.capture_is_finalizing(),
    };
    capture_free
        && !state.capture_interruption.session_is_starting()
        && state.ffmpeg_work.snapshot().current_deferral().is_none()
        && overloaded_pressure(pressure).is_none()
}

/// Every version stored the result of a check that ran to its end under
/// [`RESULT_SETTING_KEY`]. While there is one none is owed, also when it is
/// stale, or in a shape this version cannot read.
fn owed(state: &AppState, running: bool) -> Option<crate::protocol::PerformanceCheckOwed> {
    use crate::protocol::PerformanceCheckOwed;
    if running {
        return None;
    }
    let stored = state
        .database
        .load_setting::<serde_json::Value>(RESULT_SETTING_KEY);
    if !matches!(stored, Ok(None)) {
        return None;
    }
    if state.performance_check.phase.load(Ordering::SeqCst) == CHECK_NOTING {
        return Some(PerformanceCheckOwed::Later);
    }
    let attempts = Attempts::read(state);
    if attempts.finished || attempts.lost >= LOST_ATTEMPTS_LIMIT {
        return None;
    }
    let pressure = crate::host_pressure::sample_host_pressure();
    Some(if has_room_for_a_check(state, pressure) {
        PerformanceCheckOwed::Now
    } else {
        PerformanceCheckOwed::Later
    })
}

pub async fn current_state(state: &AppState) -> PerformanceCheckState {
    let running = state.performance_check.is_running();
    let result = state
        .database
        .load_setting::<PerformanceCheckResult>(RESULT_SETTING_KEY)
        .ok()
        .flatten();
    let stale = result.as_ref().is_some_and(stored_result_is_stale);
    PerformanceCheckState {
        last_run_not_recorded: state
            .performance_check
            .host_busy
            .load(Ordering::Acquire)
            .then_some(crate::protocol::PerformanceCheckNotRecorded::HostBusy),
        running,
        owed: owed(state, running),
        result,
        stale,
    }
}

/// Runs one check and keeps count of it ([`Attempts`]). Whoever holds the
/// check's slot is the only one that writes the count.
async fn run_counted(
    state: &AppState,
    check: impl std::future::Future<Output = Result<PerformanceCheckResult>>,
) -> Result<PerformanceCheckResult> {
    let _running = RunningGuard(&state.performance_check);
    if state.performance_check.cancelled() {
        bail!("a recording started first; nothing was measured");
    }
    let before = Attempts::read(state);
    if before.finished {
        return check.await;
    }
    Attempts {
        lost: before.lost.saturating_add(1),
        ..before
    }
    .store(state);
    let outcome = check.await;
    let made_way = outcome
        .as_ref()
        .is_err_and(|error| state.performance_check.cancelled() || error.is::<StudioBecameBusy>());
    if made_way {
        state
            .performance_check
            .phase
            .store(CHECK_NOTING, Ordering::SeqCst);
        let state = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(MADE_WAY_NOTE_DELAY).await;
            while state.performance_check.user_starts.load(Ordering::SeqCst) > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            before.store(&state);
            state
                .performance_check
                .phase
                .store(CHECK_IDLE, Ordering::SeqCst);
        });
    } else {
        Attempts {
            finished: true,
            lost: 0,
        }
        .store(state);
    }
    outcome
}

/// Starts the check in the background; progress and the result arrive as
/// `performance.check.progress` / `performance.check.completed` events.
pub async fn start(state: AppState, params: PerformanceCheckRunParams) -> Result<()> {
    let studio_in_use = "A capture session is running; the performance check needs an idle studio";
    if state.recording.lock().await.is_some() {
        bail!(studio_in_use);
    }
    if !state.performance_check.begin() {
        if state.performance_check.is_running() {
            bail!("A performance check is already running");
        }
        bail!(studio_in_use);
    }
    state
        .performance_check
        .host_busy
        .store(false, Ordering::Release);
    tokio::spawn(async move {
        log_machine_power(&state, "check start");
        let outcome = run_counted(&state, run_ladder(&state, &params)).await;
        // Emitted after the guard dropped so `get` never reports running
        // alongside a completed event. The payload is always the `get` shape;
        // a cancelled or failed run simply carries the previous verdict.
        if let Err(error) = outcome {
            state.emit_log(
                "warn",
                format!("Performance check did not finish: {error:#}"),
            );
        }
        state.emit_event("performance.check.completed", current_state(&state).await);
    });
    Ok(())
}

/// One line with the computer's power state (#3113): the bundle is often
/// exported after the charger went back in, so the line says what the run
/// ran on. The read starts now and logs on its own: no check or session
/// ever waits for it, and one slower than two seconds logs nothing. Windows
/// only: nothing is read elsewhere.
pub(crate) fn log_machine_power(state: &AppState, context: &'static str) {
    if !cfg!(target_os = "windows") {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let power = crate::machine_facts::sample_power_within(Duration::from_secs(2)).await;
        if let Some(power) = power {
            state.emit_log("info", crate::machine_facts::power_summary(context, &power));
        }
    });
}

/// Plan 212 S2: the Preview holds its last program frame from before rung
/// 1 until the first program frame after the last rung's session left the
/// slot, so no rung and no hand-over between rungs ever reaches it. The
/// benchmark's noise is its own scene's (plan 212 S2), committed by its
/// session beside the user's scene.
async fn run_ladder(
    state: &AppState,
    params: &PerformanceCheckRunParams,
) -> Result<PerformanceCheckResult> {
    run_ladder_with(state, params, crate::host_pressure::sample_host_pressure).await
}

/// A busy computer is turned away before the Preview holds (review of S2):
/// the hold would otherwise flash on and off for a check that never ran.
async fn run_ladder_with(
    state: &AppState,
    params: &PerformanceCheckRunParams,
    sample_pressure: impl Fn() -> Option<crate::host_pressure::HostPressureSample>,
) -> Result<PerformanceCheckResult> {
    reject_host_pressure(state, sample_pressure())?;
    let hold = crate::compositor::PreviewHoldGuard::engage(state).await;
    let result = run_ladder_under_hold(state, params, sample_pressure).await;
    hold.release().await;
    result
}

fn overloaded_pressure(
    sample: Option<crate::host_pressure::HostPressureSample>,
) -> Option<crate::host_pressure::HostPressureSample> {
    sample.filter(|sample| sample.is_overloaded())
}

/// Plan 212 D3: a rung that failed while the computer was overloaded (at its
/// start or its end) says nothing about what this computer can hold, so the
/// ladder records no verdict. A pass stands under load: it held anyway. The
/// 1-minute load average barely moves during a ~6 s encode, so the check's
/// own work does not make a weak machine read busy. A failure forced by the
/// test seam is not a measurement, so it never reads busy either. Windows
/// has no load average and never reads busy.
fn busy_failure(
    reasons: &[String],
    start: Option<crate::host_pressure::HostPressureSample>,
    end: Option<crate::host_pressure::HostPressureSample>,
) -> Option<crate::host_pressure::HostPressureSample> {
    let measured_failure = reasons.iter().any(|reason| reason != FORCED_FAILURE_REASON);
    if !measured_failure {
        return None;
    }
    overloaded_pressure(start).or_else(|| overloaded_pressure(end))
}

fn reject_host_pressure(
    state: &AppState,
    sample: Option<crate::host_pressure::HostPressureSample>,
) -> Result<()> {
    if let Some(sample) = overloaded_pressure(sample) {
        state
            .performance_check
            .host_busy
            .store(true, Ordering::Release);
        state.emit_log(
            "info",
            format!(
                "Performance check stopped: {}; no verdict recorded",
                sample.diagnostics_fields()
            ),
        );
        bail!("the computer was busy; no verdict recorded");
    }
    Ok(())
}

async fn run_ladder_under_hold(
    state: &AppState,
    params: &PerformanceCheckRunParams,
    sample_pressure: impl Fn() -> Option<crate::host_pressure::HostPressureSample>,
) -> Result<PerformanceCheckResult> {
    let started = Instant::now();
    let directory = benchmark_directory();
    tokio::fs::create_dir_all(&directory).await?;
    discard_benchmark_sessions(state, &directory).await;

    let ladder = ladder_under_ceiling(
        params.ceiling_width,
        params.ceiling_height,
        params.ceiling_fps,
    );
    let rung_count = ladder.len() as u32;
    let mut rungs = Vec::with_capacity(ladder.len());
    let mut skip_next = false;
    // #3117 review: the CPU ladder and the take's (the D3D11 path where a
    // take would compose on it) each end at their own first pass. CPU
    // consumers (the software encoder's cap, CPU Go Live headroom) read the
    // CPU verdicts; the recommendation follows the take's.
    let mut cpu_passed = false;
    let mut take_passed = false;
    let mut any_started = false;
    let mut last_start_error = None;
    // Plan 200 D4: the highest single-encode pixel rate this machine passed.
    let mut best_single_rate = None;
    // #3117: the monitor whose adapter a take would compose on, when the
    // D3D11 path can run at all.
    let d3d11_screen = d3d11_benchmark_screen(state, params).await;
    for (index, video) in ladder.into_iter().enumerate() {
        if state.performance_check.cancelled() {
            discard_benchmark_sessions(state, &directory).await;
            bail!("cancelled");
        }
        let is_floor = index as u32 + 1 == rung_count;
        let progress = PerformanceCheckProgress {
            rung_index: index as u32,
            rung_count,
            video: video.clone(),
        };
        let plan = plan_rung(
            cpu_passed,
            take_passed,
            std::mem::take(&mut skip_next),
            started.elapsed() > TOTAL_BUDGET,
            is_protected_rung(&video, is_floor),
        );
        match plan {
            RungPlan::Measure => {}
            RungPlan::Omit => continue,
            RungPlan::Skip | RungPlan::SkipCpuOnly => {
                let mut rung = PerformanceCheckRung {
                    video: video.clone(),
                    verdict: PerformanceCheckRungVerdict::Skipped,
                    encode_backend: None,
                    compositor_backend: None,
                    encoder_speed: None,
                    delivered_fps: None,
                    drain_after_stop_ms: None,
                    reasons: Vec::new(),
                    d3d11: None,
                };
                if plan == RungPlan::SkipCpuOnly
                    && let Some(screen) = d3d11_screen.as_ref()
                    && takes_d3d11_path(params, &video, &directory).await
                {
                    state.emit_log(
                        "info",
                        format!(
                            "Performance check {}x{}@{}: the CPU compositor's rung is skipped (the rung above ran far below realtime); a take composes on D3D11 here, so that path is measured.",
                            video.width, video.height, video.fps
                        ),
                    );
                    state.emit_event("performance.check.progress", progress);
                    rung.d3d11 =
                        measure_take_on_d3d11(state, screen, &video, &sample_pressure).await?;
                    any_started |= rung.d3d11.is_some();
                    take_passed |= take_verdict(&rung) == PerformanceCheckRungVerdict::Passed;
                }
                rungs.push(rung);
                continue;
            }
        }
        state.emit_event("performance.check.progress", progress);
        let pressure_start = sample_pressure();
        let (measurement, stats) = measure_rung(state, &video, &directory).await;
        let pressure_end = sample_pressure();
        discard_benchmark_sessions(state, &directory).await;
        if state.performance_check.cancelled() {
            // A rung cut short (and its encoder killed) is not a measurement;
            // logging it as "failed" would read as a verdict on this machine.
            bail!("cancelled");
        }
        if measurement.studio_busy {
            // ogre 2026-09-30: the check ran while a session was starting,
            // every rung was refused in 100 ms, and the refusals were saved
            // as "this computer cannot hold 720p". Keep the previous verdict.
            return Err(StudioBecameBusy(
                measurement
                    .start_error
                    .unwrap_or_else(|| "capture active".to_string()),
            )
            .into());
        }
        any_started |= measurement.started;
        last_start_error = measurement.start_error.clone().or(last_start_error);
        let encode_backend = stats.as_ref().and_then(|stats| stats.encode_backend);
        let mut reasons = score_rung_for_backend(&measurement, encode_backend);
        if forced_failure_above_height().is_some_and(|height| video.height > height) {
            reasons.push(FORCED_FAILURE_REASON.to_string());
        }
        if reasons.is_empty() {
            let rate = pixel_rate(&video);
            best_single_rate = Some(best_single_rate.map_or(rate, |best: u64| best.max(rate)));
        }
        if reasons.is_empty()
            && params.separate_source_recordings
            && separate_files_over_encoder_budget(&video, best_single_rate)
        {
            reasons.push(SEPARATE_FILES_OVER_BUDGET.to_string());
        }
        reject_host_pressure(state, busy_failure(&reasons, pressure_start, pressure_end))?;
        skip_next = !reasons.is_empty() && should_fast_skip_next(&measurement);
        let passed = reasons.is_empty();
        // One line per rung in the backend log: the support bundle then shows
        // what this machine measured, not only the verdict.
        state.emit_log(
            "info",
            format!(
                "Performance check {}x{}@{}: {} {measurement:?}",
                video.width,
                video.height,
                video.fps,
                if passed { "passed" } else { "failed" }
            ),
        );
        if let Some(error) = measurement.start_error.as_deref() {
            state.emit_log(
                "info",
                format!(
                    "Performance check {}x{}@{} did not start: {error}",
                    video.width, video.height, video.fps
                ),
            );
        }
        if params.separate_source_recordings {
            // Plan 200 D4: a benchmark take has no camera or screen, so it
            // cannot arm the separate files. The verdict above held the rung
            // to its budget against the best single encode measured; the
            // support bundle shows both.
            let budget = encoder_budget(&video, true, None, None);
            state.emit_log(
                "info",
                format!(
                    "Performance check {}x{}@{} with separate files: {} encoders, {:.0} Mpx/s ({:.2}x one encode); best single encode passed {:.0} Mpx/s.",
                    video.width,
                    video.height,
                    video.fps,
                    budget.encoders,
                    budget.pixels_per_second as f64 / 1e6,
                    budget.load_factor(&video),
                    best_single_rate.unwrap_or(0) as f64 / 1e6
                ),
            );
        }
        let mut rung = PerformanceCheckRung {
            video: video.clone(),
            verdict: if passed {
                PerformanceCheckRungVerdict::Passed
            } else {
                PerformanceCheckRungVerdict::Failed
            },
            encode_backend,
            compositor_backend: stats.as_ref().and_then(|stats| stats.compositor_backend),
            encoder_speed: measurement.encoder_speed,
            delivered_fps: measurement.delivered_fps,
            drain_after_stop_ms: measurement.drain_after_stop_ms,
            reasons,
            d3d11: None,
        };
        // Once the take's verdict passed, a lower rung only finishes the CPU
        // ladder: the D3D11 path is not measured again.
        let d3d11_screen_for_rung = match d3d11_screen.as_ref() {
            Some(screen) if !take_passed && takes_d3d11_path(params, &video, &directory).await => {
                Some(screen)
            }
            _ => None,
        };
        if let Some(screen) = d3d11_screen_for_rung {
            rung.d3d11 = measure_take_on_d3d11(state, screen, &video, &sample_pressure).await?;
        }
        cpu_passed |= passed;
        take_passed |= take_verdict(&rung) == PerformanceCheckRungVerdict::Passed;
        rungs.push(rung);
    }

    if !any_started {
        // Nothing was measured, so there is no verdict to keep. Saving one
        // would brand the floor "too heavy" until the key changes.
        bail!(
            "no benchmark session started ({}); no verdict recorded",
            last_start_error.as_deref().unwrap_or("no rung measured")
        );
    }
    let Some((recommended, below_floor)) = recommend(&rungs) else {
        bail!("the ladder produced no rungs");
    };
    let result = PerformanceCheckResult {
        capability_key: capability_key(),
        checked_at: chrono::Utc::now().to_rfc3339(),
        app_version: desktop_app_version(),
        duration_ms: started.elapsed().as_millis() as u64,
        recommended,
        below_floor,
        rungs,
    };
    state.database.save_setting(RESULT_SETTING_KEY, &result)?;
    state
        .performance_check
        .host_busy
        .store(false, Ordering::Release);
    Ok(result)
}

/// One rung on the D3D11 path, scored: the take's verdict for it. `None`
/// when the path did not start; a take then records on the CPU compositor
/// and says so, and that rung's own verdict stands.
async fn measure_take_on_d3d11(
    state: &AppState,
    screen: &D3d11BenchmarkScreen,
    video: &VideoSettings,
    sample_pressure: &impl Fn() -> Option<crate::host_pressure::HostPressureSample>,
) -> Result<Option<Box<PerformanceCheckRung>>> {
    let pressure_start = sample_pressure();
    let d3d11 = measure_d3d11_rung(state, screen, video).await;
    let pressure_end = sample_pressure();
    if state.performance_check.cancelled() {
        bail!("cancelled");
    }
    if !d3d11.started {
        state.emit_log(
            "info",
            format!(
                "Performance check {}x{}@{} on D3D11 did not start; the CPU compositor's verdict stands: {}",
                video.width,
                video.height,
                video.fps,
                d3d11.start_error.as_deref().unwrap_or("no reason")
            ),
        );
        return Ok(None);
    }
    let mut reasons = score_d3d11_rung(&d3d11);
    if forced_failure_above_height().is_some_and(|height| video.height > height) {
        reasons.push(FORCED_FAILURE_REASON.to_string());
    }
    reject_host_pressure(state, busy_failure(&reasons, pressure_start, pressure_end))?;
    let passed = reasons.is_empty();
    state.emit_log(
        "info",
        format!(
            "Performance check {}x{}@{} on D3D11: {} {d3d11:?}",
            video.width,
            video.height,
            video.fps,
            if passed { "passed" } else { "failed" }
        ),
    );
    Ok(Some(Box::new(PerformanceCheckRung {
        video: video.clone(),
        verdict: if passed {
            PerformanceCheckRungVerdict::Passed
        } else {
            PerformanceCheckRungVerdict::Failed
        },
        encode_backend: Some(EncodeBackend::HardwareMediaFoundation),
        compositor_backend: Some(CompositorBackend::D3d11),
        encoder_speed: None,
        delivered_fps: d3d11.encoded_fps,
        drain_after_stop_ms: d3d11.drain_after_stop_ms,
        reasons,
        d3d11: None,
    })))
}

/// Whether a take at this rung, on a monitor, would compose on the D3D11
/// path (`select_windows_d3d11_session`): no separate files (#1631: those
/// come from the CPU compositor's ISO legs), within the D3D11 envelope, and
/// (#3117 review) the take's own encoder decision hands Media Foundation
/// D3D11 textures: `feeds_d3d11_textures` is
/// [`crate::recording::windows_take_feeds_d3d11_textures`], the encoded
/// bridge on Media Foundation with every leg's probed input accepting
/// textures (plan 065, B2). A transform qualified only for system-memory
/// input keeps the CPU verdict.
fn d3d11_path_eligible(
    params: &PerformanceCheckRunParams,
    video: &VideoSettings,
    feeds_d3d11_textures: bool,
) -> bool {
    !params.separate_source_recordings
        && crate::windows_d3d11_session::windows_d3d11_output_fits_qualified_envelope(
            crate::windows_d3d11_session::WindowsD3d11VideoPlan {
                width: video.width,
                height: video.height,
                fps: video.fps,
                bitrate_kbps: video.bitrate_kbps,
            },
        )
        && feeds_d3d11_textures
}

/// [`d3d11_path_eligible`] with the take's encoder decision for this rung's
/// output (the probe the CPU rung's session just ran, cached).
async fn takes_d3d11_path(
    params: &PerformanceCheckRunParams,
    video: &VideoSettings,
    directory: &Path,
) -> bool {
    d3d11_path_eligible(params, video, true)
        && crate::recording::windows_take_feeds_d3d11_textures(&benchmark_session_params(
            video, directory,
        ))
        .await
}

/// The first available DXGI monitor, when the D3D11 path is on: its adapter
/// is the one a take on it composes and encodes on, and the D3D11 rung
/// captures it as a take does (#3117). Never built off Windows, where its
/// fields go unread.
#[derive(Debug, Clone)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
struct D3d11BenchmarkScreen {
    id: String,
    size: (u32, u32),
}

async fn d3d11_benchmark_screen(
    state: &AppState,
    params: &PerformanceCheckRunParams,
) -> Option<D3d11BenchmarkScreen> {
    #[cfg(target_os = "windows")]
    {
        let _ = state;
        if params.separate_source_recordings
            || crate::windows_d3d11_session::WindowsD3d11MediaMode::from_process_env()
                .ok()
                .is_none_or(|mode| {
                    mode == crate::windows_d3d11_session::WindowsD3d11MediaMode::Disabled
                })
        {
            return None;
        }
        let ffmpeg_path = crate::ffmpeg::resolve_ffmpeg_path(None);
        crate::devices::list_devices(&ffmpeg_path)
            .await
            .devices
            .into_iter()
            .find(|device| {
                device.kind == crate::protocol::DeviceKind::Screen
                    && device.status == crate::protocol::DeviceStatus::Available
                    && crate::screen_capture::is_windows_monitor_screen_id(&device.id)
            })
            .and_then(|device| {
                let size = (device.width?, device.height?);
                (size.0 > 0 && size.1 > 0).then_some(D3d11BenchmarkScreen {
                    id: device.id,
                    size,
                })
            })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (state, params);
        None
    }
}

/// Runs the D3D11 rung off the async runtime. Off Windows it never runs.
async fn measure_d3d11_rung(
    state: &AppState,
    screen: &D3d11BenchmarkScreen,
    video: &VideoSettings,
) -> D3d11RungMeasurement {
    #[cfg(target_os = "windows")]
    {
        let request = crate::windows_d3d11_session::benchmark::D3d11RungRequest {
            screen_id: screen.id.clone(),
            screen_size: screen.size,
            video: video.clone(),
            warmup: RUNG_WARMUP,
            measure: RUNG_MEASURE,
        };
        let worker_state = state.clone();
        tokio::task::spawn_blocking(move || {
            // #3117 review: never the Studio's coordinator. A Record pressed
            // while this rung winds down gets the Studio's media thread and
            // its own encoder; this one retires with the rung.
            let coordinator = crate::state::private_windows_d3d11_media_coordinator();
            crate::windows_d3d11_session::benchmark::measure_d3d11_rung(
                &coordinator,
                &request,
                &|| worker_state.performance_check.cancelled(),
            )
        })
        .await
        .unwrap_or_else(|error| D3d11RungMeasurement {
            target_fps: video.fps,
            start_error: Some(format!("the D3D11 rung's task failed: {error}")),
            ..D3d11RungMeasurement::default()
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (state, screen);
        D3d11RungMeasurement {
            target_fps: video.fps,
            start_error: Some("the D3D11 path runs only on Windows".to_string()),
            ..D3d11RungMeasurement::default()
        }
    }
}

/// The reason a rung failed only because the test seam below said so.
const FORCED_FAILURE_REASON: &str = "forced-by-test-seam";

/// Test seam for `smoke:performance-check`: fail every rung taller than this
/// so the step-down path runs on hardware that would pass the top rung.
fn forced_failure_above_height() -> Option<u32> {
    std::env::var("VIDEORC_PERFORMANCE_CHECK_FORCE_FAIL_ABOVE_HEIGHT")
        .ok()?
        .parse()
        .ok()
}

fn benchmark_session_params(video: &VideoSettings, directory: &Path) -> StartSessionParams {
    StartSessionParams {
        sources: SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: true,
        },
        layout: crate::protocol::default_layout_settings(),
        scene: None,
        output: OutputSettings {
            record_enabled: true,
            stream_enabled: false,
            output_directory: Some(directory.display().to_string()),
            ffmpeg_path: None,
            keep_original_mkv: false,
            // A benchmark take records a test pattern: with no camera and no
            // screen, start validation would refuse the separate files. The
            // run params carry the switch, and the ladder holds each rung to
            // the separate files' encoder budget
            // (`separate_files_over_encoder_budget`).
            separate_source_recordings: None,
            video: video.clone(),
            rtmp: RtmpSettings {
                preset: RtmpPreset::Custom,
                server_url: String::new(),
                stream_key: String::new(),
            },
        },
        audio: Default::default(),
        streaming: None,
        captions: None,
        simulcast: None,
        requested_at_ms: None,
        replay: None,
        purpose: SessionPurpose::PerformanceCheck,
    }
}

async fn measure_rung(
    state: &AppState,
    video: &VideoSettings,
    directory: &Path,
) -> (RungMeasurement, Option<DiagnosticStats>) {
    let mut measurement = RungMeasurement {
        target_fps: video.fps,
        ..RungMeasurement::default()
    };
    let start = rung_start_yielding_to_capture(
        state,
        crate::recording::start_session(state.clone(), benchmark_session_params(video, directory)),
    )
    .await;
    match start {
        Ok(Ok(_)) => measurement.started = true,
        Ok(Err(error)) => {
            let message = format!("{error:#}");
            measurement.studio_busy = start_error_means_busy_studio(&message);
            measurement.start_error = Some(message);
            return (measurement, None);
        }
        Err(cut_off) => {
            measurement.start_error = Some(cut_off.to_string());
            let _ = stop_rung_yielding_to_capture(state).await;
            return (measurement, None);
        }
    }

    let media_clock = crate::recording::active_ffmpeg_progress(state).await;
    sleep_unless_cancelled(state, RUNG_WARMUP).await;
    let pace_start = match &media_clock {
        Some(clock) => next_media_tick(state, clock).await,
        None => None,
    };
    let baseline = state.diagnostics.lock().await.clone();
    // Bridge windows publish on their own cadence; a single read at the end
    // can land between two windows and see nothing. Keep the latest reading
    // of each signal across the measured window.
    let measure_deadline = Instant::now() + RUNG_MEASURE;
    let mut stats = baseline.clone();
    while Instant::now() < measure_deadline && !state.performance_check.cancelled() {
        sleep_unless_cancelled(
            state,
            SAMPLE_INTERVAL.min(measure_deadline - Instant::now()),
        )
        .await;
        let sample = state.diagnostics.lock().await.clone();
        measurement.encoder_speed = sample
            .encoder_bridge_recording_encoder_speed
            .or(sample.encoder_speed)
            .or(measurement.encoder_speed);
        measurement.delivered_fps = sample
            .encoder_bridge_input_fps
            .or(sample.render_fps)
            .or(measurement.delivered_fps);
        stats = sample;
    }

    // FFmpeg's own `speed=` counts from process start, so the encoder's start
    // is in every reading of a 5.5 s rung; the pace between two fresh
    // progress reports is not.
    let pace_end = match (&media_clock, pace_start) {
        (Some(clock), Some(_)) => next_media_tick(state, clock).await,
        _ => None,
    };
    if let (Some((started, start_micros)), Some((ended, end_micros))) = (pace_start, pace_end)
        && let Some(pace) = encoder_media_pace(ended - started, start_micros, end_micros)
    {
        measurement.encoder_speed = Some(pace);
    }

    // The time FFmpeg needs to flush after `q` is a first-class signal: a
    // below-realtime encoder holds seconds of backlog, which is exactly what
    // cost the UHD 600 tester every recording.
    let stop_started = Instant::now();
    let stopped = stop_rung_yielding_to_capture(state).await;
    measurement.drain_after_stop_ms = Some(stop_started.elapsed().as_millis() as u64);
    measurement.finalized_cleanly =
        matches!(&stopped, Ok(status) if matches!(status.state, RecordingState::Idle));

    measurement.stalled_frames = stalled_frames(&stats).saturating_sub(stalled_frames(&baseline));
    measurement.queue_oldest_frame_age_ms =
        stats.encoder_bridge_output_queue_oldest_frame_age_high_water_ms;
    measurement.writer_active_p95_ms = stats
        .encoder_bridge_recording_writer_active_p95_ms
        .or(stats.encoder_bridge_writer_active_p95_ms);
    measurement.tick_gap_p95_ms = stats.compositor_tick_gap_p95_ms;
    measurement.fifo_write_p95_ms = stats
        .encoder_bridge_raw_video_fifo_write_p95_ms
        .or(stats.encoder_bridge_encoded_fifo_write_p95_ms);
    // Calibration aid: logs every populated timing/drop signal for the rung so
    // a new machine class can be added to performance-check-calibration.md.
    if std::env::var("VIDEORC_PERFORMANCE_CHECK_DUMP").is_ok()
        && let Ok(serde_json::Value::Object(map)) = serde_json::to_value(&stats)
    {
        let interesting: Vec<String> = map
            .iter()
            .filter(|(key, value)| {
                let key = key.to_ascii_lowercase();
                !value.is_null()
                    && [
                        "skip",
                        "drop",
                        "repeat",
                        "synthetic",
                        "fps",
                        "p95",
                        "queue",
                        "tick",
                    ]
                    .iter()
                    .any(|needle| key.contains(needle))
            })
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        state.emit_log(
            "info",
            format!("Performance check stats: {}", interesting.join(" ")),
        );
    }
    (measurement, Some(stats))
}

/// A rung's session start, bounded by [`RUNG_START_TIMEOUT`], and cut off
/// [`CANCELLED_RUNG_START_GRACE`] after the check was cancelled. It used to
/// look at its own limit alone, which outlasts [`YIELD_TO_CAPTURE_TIMEOUT`]:
/// on a slow computer Record gave up with "A capture session is starting"
/// while the rung was still starting (signed 0.40.3, Windows, 2026-12-27).
///
/// `Err` says why the start was cut off. It is dropped by then, and what it
/// left behind is gone ([`cut_off_start_is_gone`]).
async fn rung_start_yielding_to_capture<T>(
    state: &AppState,
    start: impl std::future::Future<Output = T>,
) -> std::result::Result<T, &'static str> {
    let cancelled = async {
        while !state.performance_check.cancelled() {
            tokio::time::sleep(CANCEL_POLL).await;
        }
        tokio::time::sleep(CANCELLED_RUNG_START_GRACE).await;
    };
    let why = tokio::select! {
        biased;
        started = start => return Ok(started),
        () = cancelled => "cancelled",
        () = tokio::time::sleep(RUNG_START_TIMEOUT) => "start timed out",
    };
    cut_off_start_is_gone(state).await;
    Err(why)
}

/// A dropped start is not over yet. Its FFmpeg is reaped by a task that gives
/// the capture admission back last (`UncommittedCaptureProcess`), after a
/// failed `recording.status` that only a running check keeps from the app;
/// and its encoder check still sits in the driver until its next frame. The
/// check ends after them, so the recording that waits for it meets neither.
async fn cut_off_start_is_gone(state: &AppState) {
    let still_there = || {
        state.capture_interruption.session_is_starting()
            || crate::recording::cut_off_encoder_check_runs()
    };
    if !still_there() {
        return;
    }
    let deadline = tokio::time::Instant::now() + CUT_OFF_START_CLEANUP;
    while still_there() {
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!("A performance check's cut-off start is still not gone");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(CUT_OFF_STATUS_DELIVERY).await;
}

/// Graceful stop, measured as drain time — unless the user's Record cancels
/// the check meanwhile. Then the benchmark's FFmpeg is killed: its backlog is
/// worthless, and on a below-realtime machine flushing it outlasted
/// `YIELD_TO_CAPTURE_TIMEOUT`, so Record failed with "A capture session is
/// active or finalizing" (UHD 620 field log: 13 s drain vs 8 s yield).
///
/// The stop runs as its own task: it holds `state.recording` across awaits,
/// and the kill needs that lock, so a stop that is only polled from this
/// `select!` would deadlock against the kill branch.
async fn stop_rung_yielding_to_capture(
    state: &AppState,
) -> Result<crate::protocol::RecordingStatus> {
    let stop_state = state.clone();
    let mut stop = tokio::spawn(async move { crate::recording::stop_recording(stop_state).await });
    let mut killed = false;
    loop {
        tokio::select! {
            stopped = &mut stop => {
                return stopped.unwrap_or_else(|error| {
                    Err(anyhow::anyhow!("benchmark stop task failed: {error}"))
                });
            }
            () = tokio::time::sleep(CANCEL_POLL), if !killed => {
                if state.performance_check.cancelled() {
                    killed = true;
                    if crate::recording::kill_benchmark_ffmpeg(state).await {
                        state.emit_log(
                            "info",
                            "Performance check cancelled for a recording; ended its benchmark encoder without flushing.",
                        );
                    }
                }
            }
        }
    }
}

fn stalled_frames(stats: &DiagnosticStats) -> u64 {
    stats.encoder_bridge_output_pre_encode_skipped_frames
        + stats.encoder_bridge_dropped_frames
        + stats.encoder_bridge_repeated_frames
}

async fn sleep_unless_cancelled(state: &AppState, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline && !state.performance_check.cancelled() {
        tokio::time::sleep(CANCEL_POLL.min(deadline - Instant::now())).await;
    }
}

/// Deletes every benchmark row and the media it points at. Only files inside
/// the app-owned benchmark directory are unlinked.
async fn discard_benchmark_sessions(state: &AppState, directory: &Path) {
    let paths = state
        .database
        .take_performance_check_sessions()
        .unwrap_or_default();
    for path in paths.into_iter().map(PathBuf::from) {
        if path.starts_with(directory) {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressure(load_average: f64) -> Option<crate::host_pressure::HostPressureSample> {
        Some(crate::host_pressure::HostPressureSample {
            load_average,
            logical_cores: 10,
            swap_used_mb: Some(17_000),
        })
    }

    /// Plan 212 D3: only a measured failure under load is "busy". A pass
    /// stands, a quiet failure is a verdict, and the test seam's forced
    /// failure is never judged by the host.
    #[test]
    fn a_failed_rung_on_a_busy_computer_is_no_verdict_and_a_pass_still_stands() {
        let failed = vec!["delivered-fps".to_string()];
        let forced = vec![FORCED_FAILURE_REASON.to_string()];
        assert!(busy_failure(&failed, pressure(27.0), pressure(3.0)).is_some());
        assert!(busy_failure(&failed, pressure(3.0), pressure(27.0)).is_some());
        assert!(busy_failure(&failed, pressure(3.0), pressure(3.0)).is_none());
        assert!(
            busy_failure(&failed, None, None).is_none(),
            "no load average (Windows)"
        );
        assert!(
            busy_failure(&[], pressure(27.0), pressure(27.0)).is_none(),
            "a pass stands"
        );
        assert!(busy_failure(&forced, pressure(27.0), pressure(27.0)).is_none());
        let both = vec![
            FORCED_FAILURE_REASON.to_string(),
            "delivered-fps".to_string(),
        ];
        assert!(busy_failure(&both, pressure(27.0), None).is_some());
    }

    /// A start that was cut off may end after the check has taken its row
    /// (a slow Windows PC, 2026-12-31).
    #[test]
    fn a_check_leaves_no_recovery_file_and_a_recording_still_does() {
        let state = test_state();
        let left_by = |session_id: &str| {
            let failed = crate::storage::SessionFinalization::new(
                session_id,
                "failed",
                Some(chrono::Utc::now().to_rfc3339()),
                None,
                None,
                &crate::diagnostics::starting_diagnostics(session_id, 0, "startup-failed"),
            )
            .unwrap();
            let mut left = None;
            let stored =
                crate::recording::persist_finalization_or_recovery(&state, &failed, &mut left);
            (stored.is_ok(), left)
        };
        let check = uuid::Uuid::new_v4().to_string();
        adopt_session(&state, &check).unwrap();
        assert_eq!(left_by(&check), (true, None));

        let recording = uuid::Uuid::new_v4().to_string();
        let (stored, left) = left_by(&recording);
        let left = left.expect("a recording's recovery file");
        assert!(!stored && left.is_file());
        std::fs::remove_file(left).unwrap();
    }

    fn test_state() -> AppState {
        let (events, _) = tokio::sync::broadcast::channel(16);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        )
    }

    /// Signed 0.40.3 on a slow Windows PC, 2026-12-27: Record met a rung that
    /// was still starting. The rung never looked for the cancel there, Record
    /// gave up after `YIELD_TO_CAPTURE_TIMEOUT` and was refused.
    #[tokio::test(start_paused = true)]
    async fn a_rung_that_is_still_starting_makes_way_for_a_recording() {
        let state = test_state();
        assert!(state.performance_check.begin());
        let pressed = tokio::time::Instant::now();
        state.performance_check.request_cancel();
        let start =
            rung_start_yielding_to_capture(&state, std::future::pending::<Result<()>>()).await;
        assert_eq!(start.err(), Some("cancelled"));
        assert!(
            pressed.elapsed() + Duration::from_secs(4) <= YIELD_TO_CAPTURE_TIMEOUT,
            "the clean-up still fits before Record gives up: {:?}",
            pressed.elapsed()
        );
    }

    /// A start cut off after its FFmpeg was spawned says it failed and gives
    /// the admission back from a task of its own, once that process is gone.
    /// The check used to end before that: Record met "A capture session is
    /// starting", and the app got the failed status.
    #[tokio::test(start_paused = true)]
    async fn the_check_ends_only_after_a_cut_off_start_is_gone() {
        struct ReapedLater {
            state: AppState,
            admission: Option<crate::capture_interruption::SessionStartAdmission>,
        }
        impl Drop for ReapedLater {
            fn drop(&mut self) {
                let state = self.state.clone();
                let admission = self.admission.take();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1_500)).await;
                    state.emit_event("recording.status", "failed");
                    drop(admission);
                });
            }
        }
        let state = test_state();
        let mut events = state.events.subscribe();
        // A client's relay, a moment behind.
        let relay_state = state.clone();
        let relay = tokio::spawn(async move {
            loop {
                let event = events.recv().await.expect("the failed status");
                if event.event == "recording.status" {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    return relay_state.performance_check.suppresses_event(&event.event);
                }
            }
        });
        let start = ReapedLater {
            state: state.clone(),
            admission: Some(
                state
                    .capture_interruption
                    .try_begin_session_start()
                    .expect("idle admission"),
            ),
        };
        assert!(state.performance_check.begin());
        {
            let _running = RunningGuard(&state.performance_check);
            state.performance_check.request_cancel();
            let cut_off = rung_start_yielding_to_capture(&state, async move {
                let _start = start;
                std::future::pending::<()>().await;
            })
            .await;
            assert_eq!(cut_off, Err("cancelled"));
        }
        assert!(
            state.capture_interruption.capture_admission_is_idle(),
            "Record may start as soon as the check has ended"
        );
        assert!(relay.await.expect("relay"), "no failed status for the app");
    }

    /// An ordinary computer's rung is through its start in a second or two:
    /// it is not cut in the middle, and the ladder ends right after it.
    #[tokio::test(start_paused = true)]
    async fn a_rung_that_starts_soon_after_the_cancel_is_not_cut_off() {
        let state = test_state();
        assert!(state.performance_check.begin());
        state.performance_check.request_cancel();
        let start = rung_start_yielding_to_capture(&state, async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            "started"
        })
        .await;
        assert_eq!(start, Ok("started"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_rung_nobody_cancels_keeps_its_whole_start_limit() {
        let state = test_state();
        assert!(state.performance_check.begin());
        let from = tokio::time::Instant::now();
        let start =
            rung_start_yielding_to_capture(&state, std::future::pending::<Result<()>>()).await;
        assert_eq!(start.err(), Some("start timed out"));
        assert_eq!(from.elapsed().as_secs(), RUNG_START_TIMEOUT.as_secs());
    }

    /// A cancel with no check running (or as one ends) used to stay behind,
    /// and the next check ended before its first rung.
    #[test]
    fn a_cancel_never_reaches_the_next_check() {
        let check = PerformanceCheckRuntime::default();
        check.request_cancel();
        assert!(!check.makes_way(), "none runs");
        assert!(check.begin());
        assert!(!check.begin(), "one at a time");
        assert!(check.is_running() && !check.cancelled());
        assert!(check.makes_way(), "it is asked to end, and still runs");
        assert!(check.cancelled());
        drop(RunningGuard(&check));
        assert!(!check.is_running() && !check.cancelled());
    }

    /// A check a recording ended says nothing about the computer: no verdict
    /// of its own, and the one it had stays.
    #[tokio::test]
    async fn a_check_that_made_way_keeps_the_last_verdict() {
        let state = test_state();
        let previous = sample_result(&capability_key(), false, Vec::new());
        state
            .database
            .save_setting(RESULT_SETTING_KEY, &previous)
            .expect("save");
        assert!(state.performance_check.begin());
        {
            let _running = RunningGuard(&state.performance_check);
            assert!(state.performance_check.makes_way(), "Record was pressed");
            let params = PerformanceCheckRunParams {
                ceiling_width: 1920,
                ceiling_height: 1080,
                ceiling_fps: 30,
                separate_source_recordings: false,
            };
            assert!(run_ladder_with(&state, &params, || None).await.is_err());
        }
        let after = current_state(&state).await;
        assert!(!after.running);
        assert_eq!(after.result, Some(previous));
    }

    fn stored_attempts(state: &AppState) -> Option<Attempts> {
        state
            .database
            .load_setting(ATTEMPTS_SETTING_KEY)
            .expect("read")
    }

    async fn cut_short(state: &AppState) -> Result<PerformanceCheckResult> {
        assert!(state.performance_check.makes_way(), "Record was pressed");
        bail!("cancelled")
    }

    fn is_owed(state: &AppState) -> bool {
        owed(state, state.performance_check.is_running()).is_some()
    }

    /// A new user who skipped setup before the check began never got one.
    /// The engine says it is owed until one has run to its end; one that made
    /// way for a recording does not count.
    #[tokio::test(start_paused = true)]
    async fn a_check_is_owed_until_one_ran_to_its_end() {
        let state = test_state();
        assert!(is_owed(&state), "nothing says one ever ran");

        assert!(state.performance_check.begin());
        assert!(!is_owed(&state), "one runs");
        assert!(run_counted(&state, cut_short(&state)).await.is_err());
        assert!(is_owed(&state), "it made way, so it is still owed");
        tokio::time::sleep(MADE_WAY_NOTE_DELAY * 2).await;
        assert_eq!(stored_attempts(&state), Some(Attempts::default()));
        assert!(is_owed(&state));

        assert!(state.performance_check.begin());
        let busy = async { Err(StudioBecameBusy("a session is starting".into()).into()) };
        assert!(run_counted(&state, busy).await.is_err());
        assert!(
            is_owed(&state),
            "a rung that met a session measured nothing"
        );
        tokio::time::sleep(MADE_WAY_NOTE_DELAY * 2).await;

        assert!(state.performance_check.begin());
        let failed = async { bail!("no benchmark session started") };
        assert!(run_counted(&state, failed).await.is_err());
        assert!(!is_owed(&state), "it ran to its end; it is not repeated");
        assert_eq!(
            stored_attempts(&state),
            Some(Attempts {
                finished: true,
                lost: 0
            })
        );
    }

    /// Whoever got a check from an older version does not get it again after
    /// the update: neither when the computer changed since, nor when that
    /// version stored its result in a shape this one cannot read.
    #[tokio::test]
    async fn a_result_of_an_older_version_says_a_check_ran() {
        let old_key = sample_result("performance-check-v1:old", false, Vec::new());
        let stale = serde_json::to_value(&old_key).expect("json");
        for stored in [stale, serde_json::json!({ "recommended": "720p" })] {
            let state = test_state();
            assert!(is_owed(&state));
            state
                .database
                .save_setting(RESULT_SETTING_KEY, &stored)
                .expect("save");
            assert!(!is_owed(&state), "{stored}");
            assert!(current_state(&state).await.owed.is_none());
        }
    }

    /// The note waits for the start the check made way for, however long that
    /// takes, and is there right after.
    #[tokio::test(start_paused = true)]
    async fn making_way_is_noted_once_the_start_has_answered() {
        let state = test_state();
        assert!(state.performance_check.begin());
        let start = UserStart::new(&state);
        assert!(run_counted(&state, cut_short(&state)).await.is_err());
        tokio::time::sleep(MADE_WAY_NOTE_DELAY * 20).await;
        assert_eq!(stored_attempts(&state).map(|it| it.lost), Some(1));
        assert!(is_owed(&state));
        assert!(!state.performance_check.is_running(), "the start goes on");
        drop(start);
        assert!(
            !state.performance_check.begin(),
            "the next one would count this one too"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(stored_attempts(&state), Some(Attempts::default()));
        assert!(state.performance_check.begin());
    }

    /// Record came before the check did anything: nothing is counted, and the
    /// start does not wait for it.
    #[tokio::test]
    async fn a_check_cancelled_before_it_began_counts_nothing() {
        let state = test_state();
        assert!(state.performance_check.begin());
        assert!(state.performance_check.makes_way());
        let outcome = run_counted(&state, std::future::pending()).await;
        assert!(outcome.is_err());
        assert_eq!(stored_attempts(&state), None);
        assert!(is_owed(&state));
        assert!(state.performance_check.begin());
    }

    /// Making way often never uses the attempts up.
    #[tokio::test(start_paused = true)]
    async fn making_way_never_uses_the_attempts_up() {
        let state = test_state();
        for _ in 0..LOST_ATTEMPTS_LIMIT * 3 {
            assert!(state.performance_check.begin());
            assert!(run_counted(&state, cut_short(&state)).await.is_err());
            assert!(is_owed(&state));
            tokio::time::sleep(MADE_WAY_NOTE_DELAY * 2).await;
        }
        assert_eq!(stored_attempts(&state), Some(Attempts::default()));
    }

    /// The app closed in the middle: the next start owes the check again. An
    /// engine that never comes back from one is not sent into it for ever.
    #[tokio::test]
    async fn a_check_that_never_came_back_is_owed_again_but_not_for_ever() {
        let state = test_state();
        for lost in 1..=LOST_ATTEMPTS_LIMIT {
            assert!(is_owed(&state));
            assert!(state.performance_check.begin());
            // Dropped in the middle, as when the app closes.
            let closed = tokio::time::timeout(
                Duration::from_millis(1),
                run_counted(&state, std::future::pending()),
            )
            .await;
            assert!(closed.is_err());
            assert_eq!(stored_attempts(&state).map(|it| it.lost), Some(lost));
        }
        assert!(!is_owed(&state));
    }

    /// An owed check waits for what the user has running.
    #[tokio::test]
    async fn an_owed_check_waits_for_what_runs() {
        let state = test_state();
        let calm = pressure(1.0);
        assert!(has_room_for_a_check(&state, calm));
        assert!(has_room_for_a_check(&state, None), "Windows has no load");
        assert!(!has_room_for_a_check(&state, pressure(27.0)));
        let admission = state
            .capture_interruption
            .try_begin_session_start()
            .expect("idle");
        assert!(!has_room_for_a_check(&state, calm));
        drop(admission);
        let maintenance = state.ffmpeg_work.try_begin_maintenance().expect("idle");
        assert!(!has_room_for_a_check(&state, calm));
        drop(maintenance);
        let taken = state.recording.lock().await;
        assert!(
            !has_room_for_a_check(&state, calm),
            "never waits for the slot"
        );
        drop(taken);
        assert!(has_room_for_a_check(&state, calm));
    }

    /// Record made sure no check runs, and its start is on its way: a check
    /// that begins now would take the slot from it.
    #[tokio::test]
    async fn no_check_begins_while_a_start_is_on_its_way() {
        let state = test_state();
        let start = UserStart::new(&state);
        yield_to_capture(&state).await;
        let params = PerformanceCheckRunParams {
            ceiling_width: 1920,
            ceiling_height: 1080,
            ceiling_fps: 30,
            separate_source_recordings: false,
        };
        assert!(super::start(state.clone(), params).await.is_err());
        assert!(!state.performance_check.is_running());
        drop(start);
        assert!(state.performance_check.begin());
    }

    /// The owner's Mac on 2026-10-31 (a load of 27 on 10 cores): a check on
    /// an overloaded computer measures nothing, keeps the previous verdict,
    /// and says why; a quiet `get` afterwards no longer carries the reason
    /// once a new run starts.
    #[tokio::test]
    async fn a_busy_computer_records_no_verdict_and_keeps_the_previous_one() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let previous = sample_result(&capability_key(), false, Vec::new());
        state
            .database
            .save_setting(RESULT_SETTING_KEY, &previous)
            .expect("save");
        let mut progress = state.events.subscribe();

        let outcome = run_ladder_with(
            &state,
            &PerformanceCheckRunParams {
                ceiling_width: 1920,
                ceiling_height: 1080,
                ceiling_fps: 30,
                separate_source_recordings: false,
            },
            || pressure(27.0),
        )
        .await;

        assert!(outcome.is_err(), "no verdict on a busy computer");
        assert!(
            !crate::compositor::compositor_preview_hold_active(&state).await,
            "a busy computer is turned away before the Preview holds"
        );
        let after = current_state(&state).await;
        assert_eq!(
            after.result.map(|result| result.checked_at),
            Some(previous.checked_at),
            "the previous verdict stays"
        );
        assert_eq!(
            after.last_run_not_recorded,
            Some(crate::protocol::PerformanceCheckNotRecorded::HostBusy)
        );
        while let Ok(event) = progress.try_recv() {
            assert_ne!(event.event, "performance.check.progress", "no rung ran");
            assert_ne!(
                event.event, "compositor.status",
                "the Preview never held for a check that did not run"
            );
        }
    }

    #[test]
    fn performance_check_pressure_and_wire_reason() {
        use crate::host_pressure::HostPressureSample;
        let sample = |load_average| {
            Some(HostPressureSample {
                load_average,
                logical_cores: 10,
                swap_used_mb: None,
            })
        };
        assert!(overloaded_pressure(sample(20.0)).is_some());
        assert!(overloaded_pressure(sample(19.9)).is_none());
        assert!(overloaded_pressure(None).is_none());
        let mut state = PerformanceCheckState {
            running: false,
            result: None,
            stale: false,
            owed: None,
            last_run_not_recorded: None,
        };
        assert!(
            serde_json::to_value(&state)
                .unwrap()
                .get("lastRunNotRecorded")
                .is_none()
        );
        state.last_run_not_recorded = Some(crate::protocol::PerformanceCheckNotRecorded::HostBusy);
        assert_eq!(
            serde_json::to_value(&state).unwrap()["lastRunNotRecorded"],
            "host-busy"
        );
    }

    #[test]
    fn the_user_agent_names_the_desktop_app_version_not_the_crate() {
        assert_eq!(
            desktop_user_agent_for(Some("0.9.146")),
            "Videorc-Desktop/0.9.146"
        );
        assert_eq!(
            desktop_user_agent_for(Some(" 0.9.146 ")),
            "Videorc-Desktop/0.9.146"
        );
        let crate_fallback = format!("Videorc-Desktop/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(desktop_user_agent_for(None), crate_fallback);
        assert_eq!(desktop_user_agent_for(Some("  ")), crate_fallback);
        assert!(
            reqwest::header::HeaderValue::from_str(&desktop_user_agent_for(Some("0.9.146")))
                .is_ok()
        );
    }

    fn healthy(target_fps: u32) -> RungMeasurement {
        RungMeasurement {
            started: true,
            start_error: None,
            studio_busy: false,
            target_fps,
            encoder_speed: Some(1.0),
            delivered_fps: Some(f64::from(target_fps)),
            stalled_frames: 0,
            queue_oldest_frame_age_ms: Some(50),
            writer_active_p95_ms: Some(6.0),
            tick_gap_p95_ms: Some(34.0),
            fifo_write_p95_ms: Some(3.0),
            drain_after_stop_ms: Some(300),
            finalized_cleanly: true,
        }
    }

    fn rung(video: VideoSettings, verdict: PerformanceCheckRungVerdict) -> PerformanceCheckRung {
        PerformanceCheckRung {
            video,
            verdict,
            encode_backend: None,
            compositor_backend: None,
            encoder_speed: None,
            delivered_fps: None,
            drain_after_stop_ms: None,
            reasons: Vec::new(),
            d3d11: None,
        }
    }

    #[test]
    fn run_params_carry_the_separate_source_recordings_switch() {
        // Plan 200 D4: the renderer sends the switch the next take would use.
        let on: PerformanceCheckRunParams = serde_json::from_value(serde_json::json!({
            "ceilingWidth": 3840, "ceilingHeight": 2160, "ceilingFps": 30,
            "separateSourceRecordings": true
        }))
        .unwrap();
        assert!(on.separate_source_recordings);
        // Older renderers omit it: off, and it is never written when off.
        let off: PerformanceCheckRunParams = serde_json::from_value(serde_json::json!({
            "ceilingWidth": 1920, "ceilingHeight": 1080, "ceilingFps": 30
        }))
        .unwrap();
        assert!(!off.separate_source_recordings);
        assert_eq!(
            serde_json::to_value(&off).unwrap(),
            serde_json::json!({ "ceilingWidth": 1920, "ceilingHeight": 1080, "ceilingFps": 30 })
        );
        assert_eq!(
            serde_json::to_value(&on).unwrap()["separateSourceRecordings"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn a_rung_with_separate_files_passes_only_inside_the_measured_encoder_budget() {
        // Plan 200 D4: encoder fps at a rung = the best single-encode pixel
        // rate passed / the rung's pixels; it must cover fps x load factor.
        let rung = |width, height, fps| VideoSettings {
            preset: VideoPreset::Custom,
            width,
            height,
            fps,
            bitrate_kbps: 8_000,
        };
        let uhd30 = rung(3840, 2160, 30);
        let best_uhd30 = Some(pixel_rate(&uhd30));
        // 4K30 passing alone proves 30 fps at 4K, not the 2.25x a separate-
        // files take needs (plan 158: three 4K30 encodes ran at ~21 fps).
        assert!(separate_files_over_encoder_budget(&uhd30, best_uhd30));
        // The same evidence covers 1080p30: 120 fps of 1080p / 3x = 40 >= 30.
        assert!(!separate_files_over_encoder_budget(
            &rung(1920, 1080, 30),
            best_uhd30
        ));
        // 1440p30: 67.5 fps / 2.5625x = 26.3 < 30.
        assert!(separate_files_over_encoder_budget(
            &rung(2560, 1440, 30),
            best_uhd30
        ));
        // 1080p60: 120 fps / 3x = 40 < 60.
        assert!(separate_files_over_encoder_budget(
            &rung(1920, 1080, 60),
            best_uhd30
        ));
        // No single encode passed: nothing proves the budget.
        assert!(separate_files_over_encoder_budget(
            &rung(1280, 720, 30),
            None
        ));
        assert_eq!(
            SEPARATE_FILES_OVER_BUDGET,
            "separate-files-over-encoder-budget"
        );
    }

    #[test]
    fn the_encoder_budget_counts_every_encoder_a_take_runs() {
        let rung = |width, height, fps| VideoSettings {
            preset: VideoPreset::Custom,
            width,
            height,
            fps,
            bitrate_kbps: 8_000,
        };
        let uhd = rung(3840, 2160, 30);
        let single = encoder_budget(&uhd, false, None, None);
        assert_eq!(single.encoders, 1);
        assert_eq!(single.pixels_per_second, 3840 * 2160 * 30);
        // Combined + Screen at 4K, Camera at its own 1080p (plan 200 D2).
        let separate = encoder_budget(&uhd, true, None, None);
        assert_eq!(separate.encoders, 3);
        assert_eq!(
            separate.pixels_per_second,
            2 * 3840 * 2160 * 30 + 1920 * 1080 * 30
        );
        assert!((separate.load_factor(&uhd) - 2.25).abs() < 1e-9);
        // A camera larger than the canvas is capped at it: three full encodes.
        let fhd = rung(1920, 1080, 60);
        let capped = encoder_budget(&fhd, true, Some((3840, 2160)), None);
        assert!((capped.load_factor(&fhd) - 3.0).abs() < 1e-9);
        // A dedicated stream encoder adds its own leg.
        let stream = rung(1280, 720, 30);
        let live = encoder_budget(&fhd, true, Some((1280, 720)), Some(&stream));
        assert_eq!(live.encoders, 4);
        assert_eq!(
            live.pixels_per_second,
            2 * 1920 * 1080 * 60 + 1280 * 720 * 60 + 1280 * 720 * 30
        );
    }

    #[test]
    fn a_busy_studio_refusal_is_not_a_machine_verdict() {
        // ogre 2026-09-30 support log, verbatim start errors.
        assert!(start_error_means_busy_studio(
            "A capture session is starting"
        ));
        assert!(start_error_means_busy_studio(
            "A capture session is active or finalizing"
        ));
        assert!(start_error_means_busy_studio(
            "A capture session is already running"
        ));
        assert!(!start_error_means_busy_studio("start timed out"));
        assert!(!start_error_means_busy_studio(
            "FFmpeg is unavailable: No such file or directory"
        ));
    }

    #[test]
    fn healthy_rung_passes_and_each_signal_fails_alone() {
        assert!(score_rung(&healthy(30)).is_empty());

        type Breaks = Box<dyn Fn(&mut RungMeasurement)>;
        let cases: Vec<(&str, Breaks)> = vec![
            (
                "encoder-below-realtime",
                Box::new(|m| m.encoder_speed = Some(0.9)),
            ),
            (
                "encoder-speed-unmeasured",
                Box::new(|m| m.encoder_speed = None),
            ),
            (
                "frame-rate-below-target",
                Box::new(|m| m.delivered_fps = Some(27.0)),
            ),
            (
                "frames-skipped-or-repeated",
                Box::new(|m| m.stalled_frames = 10),
            ),
            (
                "encoder-queue-backlog",
                Box::new(|m| m.queue_oldest_frame_age_ms = Some(900)),
            ),
            (
                "encoder-input-no-headroom",
                Box::new(|m| m.writer_active_p95_ms = Some(25.0)),
            ),
            (
                "compositor-cadence-unsteady",
                Box::new(|m| m.tick_gap_p95_ms = Some(80.0)),
            ),
            (
                "encoder-pipe-backpressure",
                Box::new(|m| m.fifo_write_p95_ms = Some(40.0)),
            ),
            (
                "slow-drain-after-stop",
                Box::new(|m| m.drain_after_stop_ms = Some(3_000)),
            ),
            (
                "did-not-finalize",
                Box::new(|m| m.finalized_cleanly = false),
            ),
        ];
        for (expected, mutate) in cases {
            let mut measurement = healthy(30);
            mutate(&mut measurement);
            assert_eq!(score_rung(&measurement), vec![expected.to_string()]);
        }
    }

    #[test]
    fn uhd_600_bundle_shape_fails_loudly_and_fast_skips() {
        // Numbers from support bundle 20260920-160103Z at 2560x1440@30.
        let measurement = RungMeasurement {
            encoder_speed: Some(0.277),
            delivered_fps: Some(2.5),
            stalled_frames: 343,
            queue_oldest_frame_age_ms: Some(12_000),
            fifo_write_p95_ms: Some(9_700.0),
            drain_after_stop_ms: Some(12_000),
            finalized_cleanly: false,
            ..healthy(30)
        };
        let reasons = score_rung(&measurement);
        for expected in [
            "encoder-below-realtime",
            "frame-rate-below-target",
            "frames-skipped-or-repeated",
            "encoder-queue-backlog",
            "encoder-pipe-backpressure",
            "slow-drain-after-stop",
            "did-not-finalize",
        ] {
            assert!(
                reasons.iter().any(|reason| reason == expected),
                "{expected}"
            );
        }
        assert!(should_fast_skip_next_on(&measurement, false));
        assert!(!should_fast_skip_next_on(&measurement, true));
        assert!(!should_fast_skip_next_on(&healthy(30), false));
    }

    #[test]
    fn linux_never_fast_skips_a_soft_fail() {
        let soft = RungMeasurement {
            encoder_speed: Some(0.4),
            ..healthy(30)
        };
        assert!(should_fast_skip_next_on(&soft, false));
        assert!(!should_fast_skip_next_on(&soft, true));
    }

    #[test]
    fn a_realtime_encoder_with_a_slow_start_passes_on_its_pace() {
        // Omarchy 2026-10-26, VAAPI 720p30: cumulative 0.94 after 5.5 s with a
        // ~0.33 s start; between two reports 4 s apart it made 4 s of media.
        let pace = encoder_media_pace(Duration::from_millis(4_000), 1_170_000, 5_170_000).unwrap();
        assert!((pace - 1.0).abs() < 1e-9);
        let measurement = RungMeasurement {
            encoder_speed: Some(pace),
            ..healthy(30)
        };
        assert!(
            score_rung_for_backend(&measurement, Some(EncodeBackend::HardwareVaapi)).is_empty()
        );
        // Report timing within one poll moves the pace by well under the margin.
        let late = encoder_media_pace(Duration::from_millis(4_020), 1_170_000, 5_170_000).unwrap();
        assert!(late >= MIN_ENCODER_SPEED, "{late}");
    }

    #[test]
    fn a_slow_or_stalled_encoder_fails_on_its_pace() {
        let slow = encoder_media_pace(Duration::from_secs(4), 1_000_000, 4_600_000).unwrap();
        assert!((slow - 0.9).abs() < 1e-9);
        let stalled = encoder_media_pace(Duration::from_secs(4), 2_000_000, 2_000_000).unwrap();
        assert_eq!(stalled, 0.0);
        for pace in [slow, stalled] {
            let measurement = RungMeasurement {
                encoder_speed: Some(pace),
                ..healthy(30)
            };
            assert_eq!(
                score_rung_for_backend(&measurement, Some(EncodeBackend::HardwareVaapi)),
                vec!["encoder-below-realtime".to_string()]
            );
        }
    }

    #[test]
    fn a_short_or_clockless_window_keeps_the_cumulative_speed() {
        assert_eq!(
            encoder_media_pace(Duration::from_millis(1_900), 1_000_000, 2_900_000),
            None
        );
        assert_eq!(
            encoder_media_pace(Duration::from_secs(4), 0, 4_000_000),
            None
        );
    }

    #[test]
    fn openh264_ogre_speed_does_not_fail_a_healthy_720p_rung() {
        // Omarchy 2026-09-28: OpenH264 synthetic speed ≈ 0.08 at 720p30 while
        // acceptance Record→file at 1080p already passed on the same box.
        let measurement = RungMeasurement {
            encoder_speed: Some(0.08),
            delivered_fps: Some(2.4),
            stalled_frames: 20,
            ..healthy(30)
        };
        assert!(
            score_rung_for_backend(&measurement, Some(EncodeBackend::SoftwareOpenH264)).is_empty()
        );
        assert_eq!(
            score_rung_for_backend(&measurement, Some(EncodeBackend::HardwareVaapi)),
            vec![
                "encoder-below-realtime".to_string(),
                "frame-rate-below-target".to_string(),
                "frames-skipped-or-repeated".to_string(),
            ]
        );
        assert_eq!(
            score_rung(&measurement),
            vec![
                "encoder-below-realtime".to_string(),
                "frame-rate-below-target".to_string(),
                "frames-skipped-or-repeated".to_string(),
            ]
        );
    }

    #[test]
    fn openh264_still_fails_the_uhd_600_queue_and_drain_shape() {
        let measurement = RungMeasurement {
            encoder_speed: Some(0.277),
            delivered_fps: Some(2.5),
            stalled_frames: 343,
            queue_oldest_frame_age_ms: Some(12_000),
            fifo_write_p95_ms: Some(9_700.0),
            drain_after_stop_ms: Some(12_000),
            finalized_cleanly: false,
            ..healthy(30)
        };
        let reasons = score_rung_for_backend(&measurement, Some(EncodeBackend::SoftwareOpenH264));
        for expected in [
            "encoder-queue-backlog",
            "encoder-pipe-backpressure",
            "slow-drain-after-stop",
            "did-not-finalize",
        ] {
            assert!(
                reasons.iter().any(|reason| reason == expected),
                "{expected} in {reasons:?}"
            );
        }
        for unexpected in [
            "encoder-below-realtime",
            "frame-rate-below-target",
            "frames-skipped-or-repeated",
        ] {
            assert!(
                !reasons.iter().any(|reason| reason == unexpected),
                "{unexpected} in {reasons:?}"
            );
        }
    }

    #[test]
    fn choosing_an_encoder_re_measures_but_the_default_keeps_existing_results() {
        use crate::protocol::WindowsH264EncoderPreference as Preference;
        let identity = "luid=1;pci=8086:3185:00000000:03;d3d11-driver=1";
        let key = |preference| {
            capability_key_from(
                "windows",
                "x86_64",
                &graphics_identity_for_encoder_preference(identity, preference),
                PERFORMANCE_CHECK_PIPELINE_VERSION,
            )
        };
        assert_eq!(
            key(Preference::Auto),
            capability_key_from(
                "windows",
                "x86_64",
                identity,
                PERFORMANCE_CHECK_PIPELINE_VERSION
            )
        );
        assert_ne!(key(Preference::Auto), key(Preference::QuickSync));
        assert_ne!(key(Preference::QuickSync), key(Preference::Software));
    }

    #[test]
    fn capability_key_changes_with_gpu_identity_and_pipeline_version_only() {
        let a = capability_key_from("linux", "x86_64", "linux-render-nodes=renderD128=i915", 1);
        let same = capability_key_from("linux", "x86_64", "linux-render-nodes=renderD128=i915", 1);
        let gpu = capability_key_from("linux", "x86_64", "linux-render-nodes=renderD129=amdgpu", 1);
        let pipeline =
            capability_key_from("linux", "x86_64", "linux-render-nodes=renderD128=i915", 2);
        assert!(a.starts_with("performance-check-v3:"));
        assert_eq!(a, same);
        assert_ne!(a, gpu);
        assert_ne!(a, pipeline);
    }

    const THIS_GPU: &str = "apple-silicon;metal=Apple M2 Pro";
    const OTHER_GPU: &str = "apple-silicon;metal=Apple M4 Max";

    fn verdict_with_key(capability_key: &str, app_version: &str) -> PerformanceCheckResult {
        let floor = full_ladder().last().cloned().expect("floor");
        PerformanceCheckResult {
            app_version: app_version.to_string(),
            ..sample_result(
                capability_key,
                false,
                vec![rung(floor, PerformanceCheckRungVerdict::Passed)],
            )
        }
    }

    #[test]
    fn a_v2_row_from_the_same_machine_survives_an_app_update() {
        // Written by 0.17.2 before plan 212; the app is now newer, the Mac is not.
        let key = capability_key_v2_from(
            "macos",
            "aarch64",
            THIS_GPU,
            "0.17.2",
            env!("CARGO_PKG_VERSION"),
        );
        let row = verdict_with_key(&key, "0.17.2");
        assert!(!stored_result_is_stale_for(
            &row, "macos", "aarch64", THIS_GPU, 1
        ));
        // A new GPU, or another OS, is another machine.
        assert!(stored_result_is_stale_for(
            &row, "macos", "aarch64", OTHER_GPU, 1
        ));
        assert!(stored_result_is_stale_for(
            &row, "linux", "aarch64", THIS_GPU, 1
        ));
        // A v2 row that claims another app version than the one it was hashed
        // with is not this machine's row either.
        let tampered = verdict_with_key(&key, "0.17.3");
        assert!(stored_result_is_stale_for(
            &tampered, "macos", "aarch64", THIS_GPU, 1
        ));
        // #3117 review: a v2 row measured pipeline 1 (the CPU compositor).
        // Where the pipeline moved on (Windows' D3D11 rung), the same
        // machine's row is stale too.
        assert!(stored_result_is_stale_for(
            &row, "macos", "aarch64", THIS_GPU, 2
        ));
    }

    #[test]
    fn a_v3_row_is_stale_on_a_new_gpu_or_a_pipeline_bump_never_on_an_update() {
        let key = capability_key_from("macos", "aarch64", THIS_GPU, 1);
        // Two app versions write the same v3 key; both rows stand.
        for app_version in ["0.17.2", "0.18.0"] {
            let row = verdict_with_key(&key, app_version);
            assert!(!stored_result_is_stale_for(
                &row, "macos", "aarch64", THIS_GPU, 1
            ));
            assert!(stored_result_is_stale_for(
                &row, "macos", "aarch64", OTHER_GPU, 1
            ));
            assert!(stored_result_is_stale_for(
                &row, "macos", "aarch64", THIS_GPU, 2
            ));
        }
    }

    #[test]
    fn a_v1_row_is_always_stale_and_linux_poison_stays_stale() {
        let floor = did_not_start(full_ladder().last().cloned().expect("floor"));
        let poison = sample_result("performance-check-v1:deadbeef", true, vec![floor]);
        let passed = verdict_with_key("performance-check-v1:deadbeef", "0.9.0");
        // Neither hasher reproduces a v1 key, so both re-measure once; on
        // Linux the poison row is also caught by its own rule.
        assert!(stored_result_is_stale_for(
            &poison, "linux", "x86_64", THIS_GPU, 1
        ));
        assert!(stored_result_is_stale_for(
            &passed, "linux", "x86_64", THIS_GPU, 1
        ));
        if cfg!(target_os = "linux") {
            assert!(linux_did_not_start_below_floor(&poison));
        }
    }

    fn sample_result(
        capability_key: &str,
        below_floor: bool,
        rungs: Vec<PerformanceCheckRung>,
    ) -> PerformanceCheckResult {
        PerformanceCheckResult {
            capability_key: capability_key.to_string(),
            checked_at: "2026-09-28T00:00:00Z".to_string(),
            app_version: "0.9.0".to_string(),
            duration_ms: 1_000,
            recommended: full_ladder().last().cloned().expect("floor"),
            below_floor,
            rungs,
        }
    }

    fn did_not_start(video: VideoSettings) -> PerformanceCheckRung {
        PerformanceCheckRung {
            reasons: vec!["did-not-start".to_string()],
            ..rung(video, PerformanceCheckRungVerdict::Failed)
        }
    }

    #[test]
    fn linux_v1_did_not_start_below_floor_is_poison_v2_is_not() {
        let floor = did_not_start(full_ladder().last().cloned().expect("floor"));
        let v1 = sample_result("performance-check-v1:deadbeef", true, vec![floor.clone()]);
        let v2 = sample_result("performance-check-v2:abc", true, vec![floor.clone()]);
        let passed = sample_result(
            "performance-check-v1:deadbeef",
            false,
            vec![rung(
                full_ladder().last().cloned().expect("floor"),
                PerformanceCheckRungVerdict::Passed,
            )],
        );
        if cfg!(target_os = "linux") {
            assert!(linux_did_not_start_below_floor(&v1));
        } else {
            assert!(!linux_did_not_start_below_floor(&v1));
        }
        assert!(!linux_did_not_start_below_floor(&v2));
        assert!(!linux_did_not_start_below_floor(&passed));
    }

    #[test]
    fn a_session_that_never_started_reports_only_that() {
        let measurement = RungMeasurement {
            started: false,
            ..RungMeasurement::default()
        };
        assert_eq!(score_rung(&measurement), vec!["did-not-start".to_string()]);
        assert!(!should_fast_skip_next(&measurement));
    }

    #[test]
    fn ladder_respects_the_ceiling_and_always_keeps_a_floor() {
        let labels = |rungs: Vec<VideoSettings>| -> Vec<(u32, u32)> {
            rungs.iter().map(|rung| (rung.height, rung.fps)).collect()
        };
        assert_eq!(
            labels(ladder_under_ceiling(3840, 2160, 60)),
            vec![
                (2160, 30),
                (1440, 30),
                (1080, 60),
                (1080, 30),
                (720, 30),
                (540, 30)
            ]
        );
        // The UHD 600 tester: 1440p30 selected on a 1080p display.
        assert_eq!(
            labels(ladder_under_ceiling(2560, 1440, 30)),
            vec![(1440, 30), (1080, 30), (720, 30), (540, 30)]
        );
        assert_eq!(
            labels(ladder_under_ceiling(1920, 1080, 60)),
            vec![(1080, 60), (1080, 30), (720, 30), (540, 30)]
        );
        // Portrait 1080x1920 has the pixel count of 1080p.
        assert_eq!(
            labels(ladder_under_ceiling(1080, 1920, 30)),
            vec![(1080, 30), (720, 30), (540, 30)]
        );
        // The floor is kept even under a smaller ceiling: the check never
        // comes back without a recommendation.
        assert_eq!(labels(ladder_under_ceiling(640, 360, 24)), vec![(540, 30)]);
        // 540p30 is the floor (plan 090 D1): a PC that cannot hold 720p30 in
        // software still gets something it measurably can.
        let floor = full_ladder().pop().expect("floor rung");
        assert_eq!(
            (
                floor.preset,
                floor.width,
                floor.height,
                floor.fps,
                floor.bitrate_kbps
            ),
            (VideoPreset::Tutorial540p30, 960, 540, 30, 2_500)
        );
    }

    #[test]
    fn recommendation_is_the_first_pass_or_a_flagged_floor() {
        let ladder = ladder_under_ceiling(3840, 2160, 30);
        let walked = vec![
            rung(ladder[0].clone(), PerformanceCheckRungVerdict::Failed),
            rung(ladder[1].clone(), PerformanceCheckRungVerdict::Failed),
            rung(ladder[2].clone(), PerformanceCheckRungVerdict::Passed),
        ];
        let (video, below_floor) = recommend(&walked).expect("recommendation");
        assert_eq!(
            (video.width, video.height, below_floor),
            (1920, 1080, false)
        );

        let all_failed: Vec<_> = ladder
            .iter()
            .cloned()
            .map(|video| rung(video, PerformanceCheckRungVerdict::Failed))
            .collect();
        let (video, below_floor) = recommend(&all_failed).expect("floor");
        assert_eq!((video.width, video.height, below_floor), (960, 540, true));
        assert!(recommend(&[]).is_none());

        // 720p30 too heavy, 540p30 holds: a real recommendation, not a flag.
        let held_at_the_floor: Vec<_> = ladder
            .iter()
            .cloned()
            .map(|video| {
                let verdict = if video.height == 540 {
                    PerformanceCheckRungVerdict::Passed
                } else {
                    PerformanceCheckRungVerdict::Failed
                };
                rung(video, verdict)
            })
            .collect();
        let (video, below_floor) = recommend(&held_at_the_floor).expect("floor held");
        assert_eq!((video.width, video.height, below_floor), (960, 540, false));
    }

    #[test]
    fn a_skipped_floor_is_not_reported_as_below_the_machine() {
        let ladder = ladder_under_ceiling(1920, 1080, 30);
        let unfinished = vec![
            rung(ladder[0].clone(), PerformanceCheckRungVerdict::Failed),
            rung(ladder[1].clone(), PerformanceCheckRungVerdict::Skipped),
        ];
        let (video, below_floor) = recommend(&unfinished).expect("floor");
        assert_eq!((video.width, video.height, below_floor), (1280, 720, false));
    }

    #[test]
    fn budget_and_fast_skip_never_drop_the_floor() {
        assert!(!should_skip_rung(false, true, true, true));
        assert!(should_skip_rung(false, true, false, false));
        assert!(should_skip_rung(false, false, true, false));
        assert!(should_skip_rung(true, false, false, true));
        assert!(!should_skip_rung(false, false, false, true));
    }

    /// #3117 review: 4K failed on both paths, the CPU far below realtime.
    /// The fast-skip drops the CPU's 1440p session only; a take's verdict is
    /// still open, so its D3D11 rung is owed.
    #[test]
    fn a_cpu_fast_skip_never_drops_the_takes_open_d3d11_rung() {
        use RungPlan::{Measure, Omit, Skip, SkipCpuOnly};
        // (cpu_passed, take_passed, skip_next, over_budget, protected)
        assert_eq!(plan_rung(false, false, true, false, false), SkipCpuOnly);
        // The take's verdict is in (the CPU ladder is only being finished),
        // or the wall budget ran out: the rung is dropped whole, as before.
        assert_eq!(plan_rung(false, true, true, false, false), Skip);
        assert_eq!(plan_rung(false, false, true, true, false), Skip);
        assert_eq!(plan_rung(false, false, false, true, false), Skip);
        // A protected rung is measured on both paths whatever was asked.
        assert_eq!(plan_rung(false, false, true, true, true), Measure);
        assert_eq!(plan_rung(false, false, false, false, false), Measure);
        // CPU passed above, the take still open: both paths run, as before.
        assert_eq!(plan_rung(true, false, false, false, false), Measure);
        assert_eq!(plan_rung(true, false, true, false, false), SkipCpuOnly);
        // Both ladders ended: the rest is left out, protected or not.
        assert_eq!(plan_rung(true, true, false, false, true), Omit);
        assert_eq!(plan_rung(true, true, true, true, false), Omit);

        // A D3D11-only rung is the take's verdict and leaves the CPU's as
        // skipped: the recommendation follows it.
        let ladder = ladder_under_ceiling(3840, 2160, 30);
        let mut top = rung(ladder[0].clone(), PerformanceCheckRungVerdict::Failed);
        top.d3d11 = Some(Box::new(rung(
            ladder[0].clone(),
            PerformanceCheckRungVerdict::Failed,
        )));
        let mut d3d11_only = rung(ladder[1].clone(), PerformanceCheckRungVerdict::Skipped);
        d3d11_only.d3d11 = Some(Box::new(rung(
            ladder[1].clone(),
            PerformanceCheckRungVerdict::Passed,
        )));
        assert_eq!(
            take_verdict(&d3d11_only),
            PerformanceCheckRungVerdict::Passed
        );
        let (video, below_floor) = recommend(&[top, d3d11_only]).expect("recommended");
        assert_eq!(
            (video.width, video.height, below_floor),
            (ladder[1].width, ladder[1].height, false)
        );
    }

    #[test]
    fn budget_and_fast_skip_never_drop_720p() {
        // Plan 0013: [1440, 1080, 720, 540] with slow failing top rungs ran
        // out of budget and skipped 720p, then recommended 540p.
        let ladder = ladder_under_ceiling(2560, 1440, 30);
        let floor = ladder.len() - 1;
        let p720 = ladder
            .iter()
            .position(|video| video.width == 1280 && video.height == 720)
            .expect("the ladder measures 720p");
        assert_ne!(p720, floor, "720p is not the floor since the 540p rung");
        assert!(is_protected_rung(&ladder[p720], false));
        assert!(is_protected_rung(&ladder[floor], true));
        assert!(!is_protected_rung(&ladder[0], false));
        for (index, video) in ladder.iter().enumerate() {
            let protected = is_protected_rung(video, index == floor);
            assert_eq!(
                should_skip_rung(false, true, true, protected),
                !protected,
                "{}x{}",
                video.width,
                video.height
            );
        }
    }

    fn healthy_d3d11_rung() -> D3d11RungMeasurement {
        D3d11RungMeasurement {
            started: true,
            start_error: None,
            target_fps: 30,
            encoded_fps: Some(30.0),
            skipped_frames: 0,
            compose_pressure_skips: 0,
            compose_p95_ms: Some(4.0),
            drain_after_stop_ms: Some(120),
            finalized_cleanly: true,
            error: None,
            captured_frames: 300,
            preview_read_back_frames: 330,
        }
    }

    #[test]
    fn a_healthy_d3d11_rung_passes_and_each_signal_fails_alone() {
        assert!(score_d3d11_rung(&healthy_d3d11_rung()).is_empty());
        let fails = |change: fn(&mut D3d11RungMeasurement), reason: &str| {
            let mut measurement = healthy_d3d11_rung();
            change(&mut measurement);
            assert_eq!(score_d3d11_rung(&measurement), vec![reason.to_string()]);
        };
        fails(|m| m.encoded_fps = Some(27.0), "frame-rate-below-target");
        fails(|m| m.encoded_fps = None, "frame-rate-unmeasured");
        // #3117 review: healthy encode FPS with no Preview frame read back
        // (every copy or map failed) did not measure the take's load.
        fails(
            |m| m.preview_read_back_frames = 0,
            "preview-read-back-unmeasured",
        );
        // 2 % of a 4 s window at 30 fps is 2.4 slots.
        fails(|m| m.skipped_frames = 3, "frames-skipped-or-repeated");
        fails(|m| m.compose_p95_ms = Some(36.0), "gpu-compose-no-headroom");
        fails(
            |m| m.drain_after_stop_ms = Some(2_500),
            "slow-drain-after-stop",
        );
        fails(|m| m.finalized_cleanly = false, "did-not-finalize");
        let mut not_started = healthy_d3d11_rung();
        not_started.started = false;
        assert_eq!(score_d3d11_rung(&not_started), vec!["did-not-start"]);
    }

    /// #3117 review: one NV12 pool exhaustion gave up a compose tick and
    /// left that output slot empty, and both were counted: two lost slots
    /// out of 120 read as four and failed the 2 % budget. A slot counts once.
    #[test]
    fn a_compose_skip_and_its_empty_slot_count_once() {
        let measurement = D3d11RungMeasurement {
            skipped_frames: 2,
            compose_pressure_skips: 2,
            ..healthy_d3d11_rung()
        };
        assert!(score_d3d11_rung(&measurement).is_empty());
    }

    #[test]
    fn the_iris_xe_take_fails_the_d3d11_rung_its_cpu_rung_passed() {
        // #3117: 1080p30 on the D3D11 path delivered 13.3 fps, the 16 NV12
        // textures ran out 1,024 times (1,026 skipped slots in 115 s), and
        // GPU compose took 36 ms at p95. The CPU rung had recommended 720p.
        let iris_xe = D3d11RungMeasurement {
            encoded_fps: Some(13.3),
            skipped_frames: 36,
            compose_p95_ms: Some(36.0),
            ..healthy_d3d11_rung()
        };
        assert_eq!(
            score_d3d11_rung(&iris_xe),
            vec![
                "frame-rate-below-target",
                "frames-skipped-or-repeated",
                "gpu-compose-no-headroom",
            ]
        );
    }

    #[test]
    fn only_a_texture_fed_media_foundation_take_inside_the_envelope_is_measured_on_d3d11() {
        let params = |separate: bool| PerformanceCheckRunParams {
            ceiling_width: 3840,
            ceiling_height: 2160,
            ceiling_fps: 30,
            separate_source_recordings: separate,
        };
        let p1080 = full_ladder()
            .into_iter()
            .find(|video| video.height == 1080 && video.fps == 30)
            .expect("1080p30 rung");
        assert!(d3d11_path_eligible(&params(false), &p1080, true));
        // Every rung of the ladder fits the D3D11 envelope (4K30 and 1440p60
        // are its edge).
        for video in full_ladder() {
            assert!(
                d3d11_path_eligible(&params(false), &video, true),
                "{video:?}"
            );
        }
        // Separate files come from the CPU compositor's ISO legs (#1631).
        assert!(!d3d11_path_eligible(&params(true), &p1080, true));
        // #3117 review: OpenH264, Media Foundation through FFmpeg's raw pipe,
        // or a transform qualified only for system-memory input: the take
        // records on the CPU compositor, so its verdict stands.
        assert!(!d3d11_path_eligible(&params(false), &p1080, false));
        // 4K60 needs H.264 level 5.2 and stays on the legacy bridge.
        let uhd60 = VideoSettings {
            fps: 60,
            ..full_ladder()[0].clone()
        };
        assert!(!d3d11_path_eligible(&params(false), &uhd60, true));
    }

    #[test]
    fn a_rung_keeps_its_cpu_verdict_and_carries_the_d3d11_one() {
        let video = full_ladder()[3].clone();
        let cpu = PerformanceCheckRung {
            compositor_backend: Some(CompositorBackend::Cpu),
            ..rung(video.clone(), PerformanceCheckRungVerdict::Passed)
        };
        // 1080p30: the CPU compositor held it, the D3D11 path a take with a
        // monitor composes on did not.
        let both = PerformanceCheckRung {
            d3d11: Some(Box::new(PerformanceCheckRung {
                compositor_backend: Some(CompositorBackend::D3d11),
                ..rung(video, PerformanceCheckRungVerdict::Failed)
            })),
            ..cpu.clone()
        };
        let wire = serde_json::to_value(&both).unwrap();
        assert_eq!(wire["verdict"], "passed");
        assert_eq!(wire["compositorBackend"], "cpu");
        assert_eq!(wire["d3d11"]["verdict"], "failed");
        assert_eq!(wire["d3d11"]["compositorBackend"], "d3d11");
        let back: PerformanceCheckRung = serde_json::from_value(wire).unwrap();
        assert_eq!(back, both);
        assert!(serde_json::to_value(&cpu).unwrap().get("d3d11").is_none());
        // The rung's own verdict stays the CPU's (the software cap and CPU Go
        // Live headroom read it); the recommendation follows the take's.
        assert_eq!(both.verdict, PerformanceCheckRungVerdict::Passed);
        assert_eq!(take_verdict(&both), PerformanceCheckRungVerdict::Failed);
        let p720 = rung(
            full_ladder()[4].clone(),
            PerformanceCheckRungVerdict::Passed,
        );
        let result = recommend(&[both.clone(), p720.clone()]).expect("a recommendation");
        assert_eq!(result, (p720.video.clone(), false));
        // The reverse: the CPU failed where D3D11 held; D3D11 is what a take
        // gets, so it is recommended.
        let gpu_held = PerformanceCheckRung {
            verdict: PerformanceCheckRungVerdict::Failed,
            d3d11: Some(Box::new(PerformanceCheckRung {
                verdict: PerformanceCheckRungVerdict::Passed,
                ..*both.d3d11.clone().expect("d3d11")
            })),
            ..both.clone()
        };
        let result = recommend(&[gpu_held.clone(), p720]).expect("a recommendation");
        assert_eq!(result, (gpu_held.video, false));
        // A floor the take failed is below the floor even if the CPU held it.
        let floor = PerformanceCheckRung {
            video: full_ladder().last().cloned().expect("floor"),
            ..both
        };
        assert!(recommend(&[floor]).expect("floor").1);
    }
}

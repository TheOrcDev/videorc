//! Separate source recordings (Plan 157): optional Screen + Camera ISO takes
//! from one capture session.
//!
//! One capture graph, extra writers. The compositor renders two more legs
//! (Screen alone, Camera alone) into their own frame stores; each leg gets its
//! own VideoToolbox encoder bridge and its own FFmpeg muxer. The session audio
//! bus offers every written chunk's ingredients to two PCM taps: the processed
//! microphone (→ Camera file) and the gained system contribution (→ Screen
//! file). The Combined master, preview and every stream leg are untouched.
//!
//! Pure contract helpers (validation, naming, FFmpeg args) live at the top so
//! they can be unit tested; the runtime that owns the writers follows.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::compositor::CompositorSourceIsoFrameStores;
use crate::encoder_bridge::{
    EncoderBridgeOutputRole, EncoderBridgeRecordingSession, EncoderBridgeVideoOutput,
    begin_encoder_bridge_shutdown, start_synthetic_recording_bridge,
};
use crate::protocol::{
    OutputSettings, SeparateSourceRecordingsSettings, SourceSelection, StartSessionParams,
    VideoSettings,
};
use crate::source_audio_tap::{SourceAudioTap, SourceAudioTaps};
use crate::state::AppState;

/// Stable refusal codes for session-start validation (also mirrored in TS).
pub const REFUSAL_RECORD_DISABLED: &str = "separate-source-recordings-record-disabled";
pub const REFUSAL_MISSING_CAMERA: &str = "separate-source-recordings-missing-camera";
pub const REFUSAL_MISSING_SCREEN: &str = "separate-source-recordings-missing-screen";
pub const REFUSAL_DROP_COMBINED: &str = "separate-source-recordings-drop-combined-unsupported";
/// Release test 146, plan 0001: a platform without an encoded, timestamped
/// bridge for the ISO writers refuses the take up front, before any Library
/// row exists.
pub const REFUSAL_UNSUPPORTED_PLATFORM: &str = "separate-source-recordings-unsupported-platform";
/// Where Separate source recordings can run: the ISO legs need a timestamped
/// encoded MPEG-TS bridge, VideoToolbox on macOS and Media Foundation on
/// Windows (#1631). Linux's raw YUV bridge cannot be stream-copied.
pub const SEPARATE_SOURCE_RECORDINGS_SUPPORTED: bool =
    cfg!(any(target_os = "macos", target_os = "windows"));
/// Health code when a session asked for ISO legs but the capture path cannot
/// carry them (legacy FFmpeg capture, raw YUV bridge, Windows D3D11 pump).
pub const HEALTH_UNAVAILABLE: &str = "separate-source-recordings-unavailable";
pub const HEALTH_STARTED: &str = "separate-source-recordings-started";
pub const HEALTH_FINISHED: &str = "separate-source-recordings-finished";
pub const HEALTH_ROLE_FAILED: &str = "separate-source-recordings-role-failed";
/// Plan 200 D1: the separate files stopped so Combined keeps up. One event
/// per take (the Studio's one toast); each file keeps what it recorded.
pub const HEALTH_SHED: &str = "separate-source-recordings-shed";

/// The notice's words, shown as they are by both apps (owner-approved, W135):
/// each file named with its own real end, and the main recording mentioned
/// only while it is still running.
fn shed_message(
    kept: crate::encoder_bridge::SourceIsoShedFrames,
    fps: u32,
    main_is_recording: bool,
) -> String {
    let end = |frames: u64| timecode(frames * 1_000 / u64::from(fps.max(1)));
    let files = match (kept.screen.map(end), kept.camera.map(end)) {
        (Some(screen), Some(camera)) if screen == camera => {
            format!(" The separate files end at {screen}.")
        }
        (Some(screen), Some(camera)) => {
            format!(" The Screen file ends at {screen} and the Camera file at {camera}.")
        }
        (Some(screen), None) => format!(" The Screen file ends at {screen}."),
        (None, Some(camera)) => format!(" The Camera file ends at {camera}."),
        (None, None) => String::new(),
    };
    let main = if main_is_recording {
        " Your main recording keeps going."
    } else {
        ""
    };
    format!("Your computer couldn't keep up.{files}{main}")
}

/// "0:04", "1:02:05": the apps' `formatTimecode`.
fn timecode(ms: u64) -> String {
    let total = ms / 1_000;
    let (hours, minutes, seconds) = (total / 3_600, total % 3_600 / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Why a role ended before Stop without failing: its file closes cleanly at
/// the boundary, publishes and exports like a full take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceIsoEarlyEnd {
    /// Its selected source was turned off (plan 158).
    SourceRemoved,
    /// Plan 200 D1: shed under encoder pressure so Combined keeps up.
    Shed,
}

impl SourceIsoEarlyEnd {
    /// `sourceIsoOutcome` in the row's diagnostics and the session log code.
    pub const fn outcome(self) -> &'static str {
        match self {
            Self::SourceRemoved => "source-removed",
            Self::Shed => "shed",
        }
    }

    fn reason(self, role: RecordingRole) -> String {
        match self {
            Self::SourceRemoved => format!(
                "{} recording ended because its selected source was removed.",
                role.title_suffix()
            ),
            Self::Shed => format!(
                "{} recording stopped to keep the main recording smooth.",
                role.title_suffix()
            ),
        }
    }
}

/// How long the stop path waits for an ISO muxer to flush after its video
/// FIFO hit EOF before it is killed and the file kept as recovery media.
const ISO_MUXER_EXIT_GRACE: Duration = Duration::from_secs(20);
const ISO_BRIDGE_TEARDOWN_GRACE: Duration = Duration::from_secs(3);

#[cfg(test)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceIsoTeardownTiming {
    session_id: String,
    role: RecordingRole,
    phase: &'static str,
    at_ms: f64,
}

#[cfg(test)]
static SOURCE_ISO_TEARDOWN_TRACE: std::sync::Mutex<Vec<SourceIsoTeardownTiming>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn test_trace_teardown(session_id: &str, role: RecordingRole, phase: &'static str) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("VIDEORC_SOURCE_ISO_RUNTIME_DIR").is_some()) {
        return;
    }
    let at_ms = crate::encoder_bridge::test_source_iso_trace_ms(Instant::now());
    let mut trace = SOURCE_ISO_TEARDOWN_TRACE
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if trace.len() < 128 {
        trace.push(SourceIsoTeardownTiming {
            session_id: session_id.into(),
            role,
            phase,
            at_ms,
        });
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_take_source_iso_teardown_trace() -> Vec<SourceIsoTeardownTiming> {
    std::mem::take(
        &mut *SOURCE_ISO_TEARDOWN_TRACE
            .lock()
            .unwrap_or_else(|p| p.into_inner()),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecordingRole {
    Combined,
    Screen,
    Camera,
}

impl RecordingRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Combined => "combined",
            Self::Screen => "screen",
            Self::Camera => "camera",
        }
    }

    /// Library title suffix for a sibling row.
    pub const fn title_suffix(self) -> &'static str {
        match self {
            Self::Combined => "Combined",
            Self::Screen => "Screen",
            Self::Camera => "Camera",
        }
    }

    /// The audio track each ISO file carries.
    const fn audio_track_title(self) -> &'static str {
        match self {
            Self::Combined => "Mix",
            Self::Screen => "System audio",
            Self::Camera => "Microphone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIsoPlan {
    pub keep_combined: bool,
    pub roles: Vec<RecordingRole>,
}

impl SourceIsoPlan {
    pub fn from_settings(settings: &SeparateSourceRecordingsSettings) -> Option<Self> {
        if !settings.enabled {
            return None;
        }
        let mut roles = Vec::with_capacity(3);
        if settings.keep_combined {
            roles.push(RecordingRole::Combined);
        }
        roles.push(RecordingRole::Screen);
        roles.push(RecordingRole::Camera);
        Some(Self {
            keep_combined: settings.keep_combined,
            roles,
        })
    }

    /// The ISO roles (never Combined).
    pub fn iso_roles(&self) -> impl Iterator<Item = RecordingRole> + '_ {
        self.roles
            .iter()
            .copied()
            .filter(|role| *role != RecordingRole::Combined)
    }
}

/// Validate ISO settings against the rest of the start params.
///
/// When ISO is off this is a no-op. When on, local recording must be enabled,
/// both a camera and a screen/window source must be selected, and the
/// Combined master must be kept (decision D1; dropping it is a protocol
/// reservation, not a shipped behavior — refuse rather than silently keep).
pub fn validate_separate_source_recordings(params: &StartSessionParams) -> Result<()> {
    validate_separate_source_recordings_on(params, SEPARATE_SOURCE_RECORDINGS_SUPPORTED)
}

fn validate_separate_source_recordings_on(
    params: &StartSessionParams,
    platform_supported: bool,
) -> Result<()> {
    let settings = separate_settings(&params.output);
    if !settings.enabled {
        return Ok(());
    }
    if !platform_supported {
        bail!(
            "{REFUSAL_UNSUPPORTED_PLATFORM}: Separate source recordings work on Mac and Windows only for now. Turn them off in Output to record."
        );
    }
    if !params.output.record_enabled {
        bail!(
            "{REFUSAL_RECORD_DISABLED}: Separate source recordings need local recording turned on."
        );
    }
    if !settings.keep_combined {
        bail!(
            "{REFUSAL_DROP_COMBINED}: Separate source recordings always keep the Combined recording in this release."
        );
    }
    validate_source_eligibility(&params.sources)?;
    Ok(())
}

pub fn validate_source_eligibility(sources: &SourceSelection) -> Result<()> {
    let has_camera = sources
        .camera_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    let has_screen = sources
        .screen_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
        || sources
            .window_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
    if !has_camera {
        bail!(
            "{REFUSAL_MISSING_CAMERA}: Separate source recordings need a camera and a screen or window."
        );
    }
    if !has_screen {
        bail!(
            "{REFUSAL_MISSING_SCREEN}: Separate source recordings need a camera and a screen or window."
        );
    }
    Ok(())
}

pub fn separate_settings(output: &OutputSettings) -> SeparateSourceRecordingsSettings {
    output.separate_source_recordings.unwrap_or_default()
}

pub fn armed_plan(output: &OutputSettings) -> Option<SourceIsoPlan> {
    SourceIsoPlan::from_settings(&separate_settings(output))
}

/// Plan 200 D2: the Camera file's raster. The camera's own size, never
/// larger than the canvas: a larger camera scales down to fit inside it with
/// its aspect kept, and both sides round down to even (never an upscale).
/// An unknown camera format keeps the canvas, the plan 157 behavior.
pub fn camera_leg_size(camera: Option<(u32, u32)>, canvas: (u32, u32)) -> (u32, u32) {
    // The epsilon keeps an exact fit (1080 / 3024 * 4032 = 1440) from losing
    // two pixels to floating-point rounding.
    let even_floor = |value: f64| ((value / 2.0 + 1e-6).floor() as u32 * 2).max(2);
    let canvas_even = (canvas.0.max(2) & !1, canvas.1.max(2) & !1);
    let Some((width, height)) = camera.filter(|(width, height)| *width > 0 && *height > 0) else {
        return canvas;
    };
    let scale = (f64::from(canvas.0) / f64::from(width))
        .min(f64::from(canvas.1) / f64::from(height))
        .min(1.0);
    (
        even_floor(f64::from(width) * scale).min(canvas_even.0),
        even_floor(f64::from(height) * scale).min(canvas_even.1),
    )
}

/// The bitrate floor at 1080p30, scaled by pixel rate for other legs.
const CAMERA_LEG_FLOOR_KBPS_AT_1080P30: u64 = 4_000;

/// Plan 200 D2: the Camera file's bitrate is the canvas bitrate scaled by the
/// leg's share of the canvas pixels, with a floor of 4 Mbps at 1080p30
/// (scaled by pixel rate), never above the canvas bitrate.
pub fn camera_leg_bitrate_kbps(
    canvas_kbps: u32,
    leg: (u32, u32),
    canvas: (u32, u32),
    fps: u32,
) -> u32 {
    let leg_pixels = u64::from(leg.0) * u64::from(leg.1);
    let canvas_pixels = (u64::from(canvas.0) * u64::from(canvas.1)).max(1);
    let scaled = u64::from(canvas_kbps) * leg_pixels / canvas_pixels;
    let floor =
        CAMERA_LEG_FLOOR_KBPS_AT_1080P30 * leg_pixels * u64::from(fps.max(1)) / (1920 * 1080 * 30);
    u32::try_from(scaled.max(floor))
        .unwrap_or(u32::MAX)
        .min(canvas_kbps)
}

/// Plan 200 D2: the selected camera's current frame size, when it is live
/// right now. Recording arms the Camera leg at this size.
pub async fn live_camera_format(state: &AppState, sources: &SourceSelection) -> Option<(u32, u32)> {
    let selected = sources.camera_id.as_deref()?;
    let source = crate::preview_camera::preview_camera_frame_source(state).await?;
    if source.source_key()?.id != selected {
        return None;
    }
    let frame = crate::preview_camera::preview_camera_latest_frame_info(state).await?;
    Some((frame.width, frame.height))
}

/// How long arming waits for a cold camera's first frame before the Camera
/// leg falls back to the canvas size (plan 200 D2).
const ARM_CAMERA_FORMAT_WAIT: Duration = Duration::from_secs(2);
const ARM_CAMERA_FORMAT_POLL: Duration = Duration::from_millis(20);

/// Plan 200 D2: the Camera leg's size is fixed before the compositor starts,
/// but a camera the layout retired (a Screen-only scene) or one still cold
/// has no frame yet. Start the selected camera the same way the separate
/// capture preparation does (it reuses this generation afterwards) and wait,
/// bounded, for its first frame. `None` keeps the canvas size, with a log
/// line saying why.
pub async fn arm_camera_format(
    state: &AppState,
    params: &StartSessionParams,
    ffmpeg_path: &str,
) -> Option<(u32, u32)> {
    if let Some(format) = live_camera_format(state, &params.sources).await {
        return Some(format);
    }
    let selected = params.sources.camera_id.as_deref()?;
    let current = crate::preview_camera::preview_camera_frame_source(state).await;
    let running = current
        .as_ref()
        .and_then(|source| source.source_key())
        .is_some_and(|key| key.id == selected);
    let live = running
        || crate::preview_camera::start_preview_camera_and_wait(
            state.clone(),
            crate::protocol::PreviewCameraStartParams {
                sources: params.sources.clone(),
                layout: params.layout.clone(),
                video: params.output.video.clone(),
                ffmpeg_path: Some(ffmpeg_path.to_owned()),
            },
        )
        .await
        .state
            == crate::protocol::PreviewCameraState::Live;
    let format = if live {
        poll_camera_format(
            || live_camera_format(state, &params.sources),
            ARM_CAMERA_FORMAT_WAIT,
            ARM_CAMERA_FORMAT_POLL,
        )
        .await
    } else {
        None
    };
    if format.is_none() {
        state.emit_log(
            "warn",
            format!(
                "Separate source recordings: the camera reported no frame within {} ms of Record; the Camera file uses the {}x{} recording size.",
                ARM_CAMERA_FORMAT_WAIT.as_millis(),
                params.output.video.width,
                params.output.video.height
            ),
        );
    }
    format
}

/// Probe until a format appears or `wait` runs out (always probes once).
async fn poll_camera_format<F, Fut>(
    mut probe: F,
    wait: Duration,
    interval: Duration,
) -> Option<(u32, u32)>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<(u32, u32)>>,
{
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        if let Some(format) = probe().await {
            return Some(format);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(interval).await;
    }
}

/// MKV path for one ISO role beside the Combined file. Combined keeps the
/// legacy name (every startup/ownership check keys on it); the ISO files
/// insert the role before the extension so the three sort together.
pub fn recording_role_mkv_path(combined_mkv_path: &Path, role: RecordingRole) -> PathBuf {
    if role == RecordingRole::Combined {
        return combined_mkv_path.to_path_buf();
    }
    let stem = combined_mkv_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("videorc-session");
    combined_mkv_path.with_file_name(format!("{stem}-{}.mkv", role.as_str()))
}

/// The private folder a separate file is captured in (`.videorc-iso-<uuid>`).
const CAPTURE_DIRECTORY_PREFIX: &str = ".videorc-iso-";

fn is_capture_directory(directory: &Path) -> bool {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.strip_prefix(CAPTURE_DIRECTORY_PREFIX)
                .is_some_and(|rest| !rest.is_empty())
        })
}

/// Plan 200 C6: where a separate file's MP4 is published. A file that
/// stopped early is still in its private capture folder; its MP4 goes to the
/// public recordings folder beside Combined, under its `-screen`/`-camera`
/// name. Any other recording publishes beside its MKV, as before.
pub fn public_mp4_output_path(input: &Path) -> PathBuf {
    if let (Some(directory), Some(name)) = (input.parent(), input.file_name())
        && is_capture_directory(directory)
        && let Some(public) = directory.parent()
    {
        return public.join(name).with_extension("mp4");
    }
    input.with_extension("mp4")
}

/// Plan 200 C6: removes the private capture folder holding `path` once it is
/// empty (after a publish, an export or a deletion). Never removes anything
/// else: `remove_dir` refuses a folder that still holds a file.
pub fn remove_empty_capture_directory(path: &Path) {
    if let Some(directory) = path.parent()
        && is_capture_directory(directory)
    {
        let _ = std::fs::remove_dir(directory);
    }
}

fn iso_video_fifo_path(session_id: &str, role: RecordingRole) -> PathBuf {
    crate::fifo::transport_path(&format!(
        "videorc-iso-{}-encoder-bridge-{session_id}.h264",
        role.as_str()
    ))
}

fn iso_audio_fifo_path(session_id: &str, role: RecordingRole) -> PathBuf {
    crate::fifo::transport_path(&format!(
        "videorc-iso-{}-audio-{session_id}.f32le",
        role.as_str()
    ))
}

/// FFmpeg argv for one ISO muxer: PCM tap first (so FFmpeg opens it before
/// draining video, as the Combined muxer does), then the encoded bridge FIFO,
/// stream copy + PCM, `-shortest` so video EOF ends the file.
pub(crate) fn iso_muxer_ffmpeg_args(
    video_fifo: &Path,
    audio_fifo: Option<&Path>,
    video_output: EncoderBridgeVideoOutput,
    fps: u32,
    role: RecordingRole,
    output_mkv: &Path,
    track_shift_ms: i32,
) -> Result<Vec<String>> {
    let mut args = crate::recording::bridge_ffmpeg_base_args();
    // A path created after preflight must never be overwritten.
    for arg in &mut args {
        if arg == "-y" {
            *arg = "-n".into();
        }
    }
    let mut next_input_index = 0;
    let audio_input_index = audio_fifo.map(|path| {
        args.extend(crate::ffmpeg_input_queue::input_thread_queue_size("1024"));
        args.extend([
            "-f".to_string(),
            "f32le".to_string(),
            "-ar".to_string(),
            "48000".to_string(),
            "-ac".to_string(),
            "2".to_string(),
            "-i".to_string(),
            crate::ffmpeg::ffmpeg_file_path(path),
        ]);
        let index = next_input_index;
        next_input_index += 1;
        index
    });
    let video_input_index = crate::recording::append_bridge_encoded_video_input_args(
        &mut args,
        &mut next_input_index,
        video_fifo,
        video_output,
        fps,
        crate::recording::ENCODED_RECORDING_INPUT_THREAD_QUEUE_PACKETS,
    )
    .context(
        "Separate source recordings need an encoded VideoToolbox or Media Foundation bridge",
    )?;
    args.extend([
        "-map".to_string(),
        format!("{video_input_index}:v:0"),
        "-c:v".to_string(),
        "copy".to_string(),
    ]);
    if let Some(audio_input_index) = audio_input_index {
        let filter = iso_audio_timing_filter(track_shift_ms)
            .map_or_else(|| "apad".into(), |filter| format!("{filter},apad"));
        let filter = format!("{filter},{ISO_PCM_PACKET_FILTER}");
        args.extend(["-af".to_string(), filter]);
        args.extend([
            "-map".to_string(),
            format!("{audio_input_index}:a?"),
            // `title` is what MKV players show; `handler_name` is the tag the
            // MP4 export (`-c:a aac`, stream metadata copied) writes into the
            // `hdlr` box, so the role survives finalization.
            "-metadata:s:a:0".to_string(),
            format!("title={}", role.audio_track_title()),
            "-metadata:s:a:0".to_string(),
            format!("handler_name={}", role.audio_track_title()),
            "-c:a".to_string(),
            "pcm_s16le".to_string(),
        ]);
    }
    args.extend([
        "-shortest".to_string(),
        "-f".to_string(),
        "matroska".to_string(),
        crate::ffmpeg::ffmpeg_file_path(output_mkv),
    ]);
    configure_iso_local_muxer(&mut args, output_mkv, fps)?;
    Ok(args)
}

/// Native H264 may omit SPS VUI timing. A bounded MPEG-TS probe can then
/// mistake its 90kHz timestamp timebase for the Matroska DefaultDuration.
/// Output -r with stream copy declares the known nominal cadence without
/// changing encoded access units or their PTS/DTS. Target the literal local
/// file boundary: encoded Shared/split graphs use separate FLV outputs, not
/// tee, so destination stream parameters remain untouched. Flush packets and
/// close a cluster at least every500ms: a crash must preserve decodable media,
/// not merely an unwritten AVIO buffer or a header without a complete cluster.
pub(crate) fn configure_iso_local_muxer(
    args: &mut Vec<String>,
    output: &Path,
    fps: u32,
) -> Result<()> {
    anyhow::ensure!(fps > 0, "Separate recording frame rate must be positive");
    let output = crate::ffmpeg::ffmpeg_file_path(output);
    let index = args
        .iter()
        .position(|arg| arg == &output)
        .context("Separate recording local output is missing from the muxer graph")?;
    anyhow::ensure!(
        args[..index]
            .windows(2)
            .rev()
            .find(|pair| pair[0] == "-c:v")
            .is_some_and(|pair| pair[1] == "copy"),
        "Separate recording nominal frame rate requires a stream-copy output"
    );
    args.splice(
        index..index,
        [
            "-r:v".to_string(),
            fps.to_string(),
            "-flush_packets".into(),
            "1".into(),
            "-cluster_time_limit".into(),
            "500".into(),
        ],
    );
    Ok(())
}

/// The bus already applies source gain/mute/delay. Only its common residual
/// track shift remains, exactly as on the Combined file.
fn iso_audio_timing_filter(track_shift_ms: i32) -> Option<String> {
    match track_shift_ms.cmp(&0) {
        std::cmp::Ordering::Less => Some(format!(
            "atrim=start={:.3},asetpts=PTS-STARTPTS",
            f64::from(track_shift_ms.saturating_abs()) / 1000.0,
        )),
        std::cmp::Ordering::Greater => Some(format!("adelay={track_shift_ms}:all=1")),
        std::cmp::Ordering::Equal => None,
    }
}

/// PCM frames from the FIFO can contain 4096 samples (85ms). FFmpeg's
/// shortest queue discards a whole frame crossing video EOF. Split after all
/// timing/processing/padding so the loss is bounded to 10ms at 48kHz without
/// changing samples, gain, or timestamps. AAC stream outputs are untouched.
pub(crate) const ISO_PCM_PACKET_FILTER: &str = "asetnsamples=n=480:p=0";

pub(crate) fn bound_combined_iso_pcm_packets(args: &mut [String]) {
    for codec in 0..args.len().saturating_sub(1) {
        if args[codec] == "-c:a"
            && args[codec + 1] == "pcm_s16le"
            && let Some(filter) = (0..codec).rev().find(|&index| args[index] == "-af")
        {
            args[filter + 1].push(',');
            args[filter + 1].push_str(ISO_PCM_PACKET_FILTER);
        }
    }
}

/// Only output tags change: internal bus identity remains microphone.
pub(crate) fn stamp_combined_audio_metadata(args: &mut Vec<String>) {
    let mut index = 1;
    while index < args.len() {
        if args[index] == "title=Microphone" && args[index - 1].starts_with("-metadata:s:a:") {
            args[index] = "title=Mix".into();
            let key = args[index - 1].clone();
            args.splice(index + 1..index + 1, [key, "handler_name=Mix".into()]);
            index += 2;
        }
        index += 1;
    }
}

/// One ISO role's writers.
pub struct SourceIsoWriter {
    pub role: RecordingRole,
    pub mkv_path: PathBuf,
    intended_mkv_path: PathBuf,
    video_fifo: PathBuf,
    video_fifo_owned: bool,
    audio_fifo: Option<PathBuf>,
    bridge: Option<EncoderBridgeRecordingSession>,
    child: Option<tokio::process::Child>,
    pid: u32,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    #[cfg(all(test, unix))]
    reader_resume_task: Option<tokio::task::JoinHandle<()>>,
}

impl std::fmt::Debug for SourceIsoWriter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceIsoWriter")
            .field("role", &self.role)
            .field("mkv_path", &self.mkv_path)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Everything an ISO-armed session owns beyond the Combined pipeline.
#[derive(Debug)]
pub struct SourceIsoRuntime {
    pub writers: Vec<SourceIsoWriter>,
    pub taps: Arc<SourceAudioTaps>,
    session_id: String,
    ffmpeg_path: String,
    fps: u32,
    track_shift_ms: i32,
    epoch: Arc<std::sync::OnceLock<Instant>>,
    keep_original_media: bool,
    stop: Arc<std::sync::atomic::AtomicBool>,
    stop_at: Arc<std::sync::OnceLock<Instant>>,
    supervisors: Vec<(RecordingRole, tokio::task::JoinHandle<()>)>,
    #[cfg(test)]
    abort_done: Option<tokio::sync::oneshot::Sender<bool>>,
    #[cfg(test)]
    owned_pids: Vec<u32>,
}

/// What the stop path learned about one role's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedSourceIsoRole {
    pub role: RecordingRole,
    pub mkv_path: PathBuf,
    /// `Ok` when the muxer exited 0 within the grace; `Err(reason)` otherwise
    /// (the file is kept as recovery media and the row is marked failed).
    pub outcome: std::result::Result<(), String>,
    pub duration_ms: Option<i64>,
    pub fps: u32,
    pub end_reason: Option<String>,
    /// Why `end_reason` is set (plan 200 D1).
    pub early_end: Option<SourceIsoEarlyEnd>,
    pub expect_audio: bool,
    pub muxer_exit_code: Option<i32>,
    /// The supervisor already emitted `HEALTH_ROLE_FAILED` for `outcome`'s
    /// reason while the take ran: one event per role per take.
    pub failure_reported: bool,
}

/// Inputs shared by ISO construction and the Combined startup barrier.
pub struct SourceIsoStartParams<'a> {
    pub state: &'a AppState,
    pub session_id: &'a str,
    pub plan: SourceIsoPlan,
    pub combined_mkv_path: &'a Path,
    pub ffmpeg_path: &'a str,
    pub video: &'a VideoSettings,
    pub video_output: EncoderBridgeVideoOutput,
    pub frame_stores: CompositorSourceIsoFrameStores,
    pub video_epoch: Arc<std::sync::OnceLock<Instant>>,
    pub bitrate_kbps: u32,
    /// The Media Foundation input topology Combined's hardware probe settled
    /// on (plan 065 B2: some Intel Quick Sync encoders pass only with
    /// SystemMemory). Every ISO leg opens its own MFT and takes the same one.
    pub(crate) input_topology: crate::windows_d3d11_encoder_contract::MediaFoundationInputTopology,
    pub track_shift_ms: i32,
    pub keep_original_media: bool,
    pub start_barrier: Option<Arc<crate::encoder_bridge::RecordingStartBarrier>>,
}

/// Creates the PCM taps for the roles the plan records. Called BEFORE the
/// audio bus is attached so the bus can be handed the taps immediately.
pub fn prepare_source_audio_taps(
    session_id: &str,
    plan: &SourceIsoPlan,
) -> Result<SourceAudioTaps> {
    let mut taps = SourceAudioTaps::default();
    for role in plan.iso_roles() {
        let path = iso_audio_fifo_path(session_id, role);
        if let Err(error) = crate::fifo::create_audio_new(&path) {
            taps.abort_all();
            for prior in [taps.microphone.as_ref(), taps.system.as_ref()]
                .into_iter()
                .flatten()
            {
                let _ = crate::fifo::cleanup(prior.path());
            }
            return Err(error.into());
        }
        let tap = SourceAudioTap::spawn(path, role.as_str());
        match role {
            RecordingRole::Camera => taps.microphone = Some(tap),
            RecordingRole::Screen => taps.system = Some(tap),
            RecordingRole::Combined => {}
        }
    }
    Ok(taps)
}

/// The PCM FIFO a role's muxer reads: the microphone tap for the Camera file,
/// the system tap for the Screen file. The Combined muxer reads the bus FIFO,
/// never a tap.
pub(crate) fn role_audio_fifo(taps: &SourceAudioTaps, role: RecordingRole) -> Option<PathBuf> {
    let tap = match role {
        RecordingRole::Camera => taps.microphone.as_ref(),
        RecordingRole::Screen => taps.system.as_ref(),
        RecordingRole::Combined => None,
    };
    tap.map(|tap| tap.path().to_path_buf())
}

/// Synchronously constructs every ISO writer under an armed cleanup guard.
/// The caller constructs Combined and awaits the shared readiness barrier.
/// On failure every started writer is torn down; the caller rejects startup
/// (an armed ISO take that silently became Combined-only is the one thing
/// this feature must never do).
pub fn start_source_iso_writers(
    params: SourceIsoStartParams<'_>,
    taps: Arc<SourceAudioTaps>,
) -> Result<SourceIsoStartGuard> {
    let SourceIsoStartParams {
        state,
        session_id,
        plan,
        combined_mkv_path,
        ffmpeg_path,
        video,
        video_output,
        frame_stores,
        video_epoch,
        bitrate_kbps,
        input_topology,
        track_shift_ms,
        keep_original_media,
        start_barrier,
    } = params;
    // Install cancellation ownership before allocating the first role resource.
    let mut guard = SourceIsoStartGuard::new(
        SourceIsoRuntime {
            writers: Vec::new(),
            taps: taps.clone(),
            session_id: session_id.to_string(),
            ffmpeg_path: ffmpeg_path.to_string(),
            fps: video.fps,
            track_shift_ms,
            epoch: video_epoch.clone(),
            keep_original_media,
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            stop_at: start_barrier.as_ref().map_or_else(
                || Arc::new(std::sync::OnceLock::new()),
                |barrier| barrier.stop_boundary(),
            ),
            supervisors: Vec::new(),
            #[cfg(test)]
            abort_done: None,
            #[cfg(test)]
            owned_pids: Vec::new(),
        },
        state,
    );
    let writers = &mut guard.runtime.as_mut().expect("armed guard").writers;
    let result: Result<()> = (|| {
        for role in plan.iso_roles() {
            let mkv_path = recording_role_mkv_path(combined_mkv_path, role);
            if mkv_path.exists() {
                bail!(
                    "Refusing to start the {} recording because {} already exists",
                    role.as_str(),
                    mkv_path.display()
                );
            }
            // FFmpeg writes inside a private directory. A concurrently created
            // public sibling cannot be overwritten or mistaken for our media.
            let intended_mkv_path = mkv_path;
            let directory = intended_mkv_path
                .parent()
                .context("ISO output parent")?
                .join(format!(".videorc-iso-{}", uuid::Uuid::new_v4()));
            #[cfg(unix)]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(not(unix))]
            let builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&directory)?;
            if let Err(error) = crate::session_ops::sync_session_file_parent(&directory) {
                let _ = std::fs::remove_dir(&directory);
                return Err(error.into());
            }
            let mkv_path = directory.join(
                intended_mkv_path
                    .file_name()
                    .context("ISO output filename")?,
            );
            if let Err(error) = state
                .database
                .set_source_iso_capture_path(&format!("{session_id}-{}", role.as_str()), &mkv_path)
            {
                let _ = std::fs::remove_dir(&directory);
                return Err(error);
            }
            let video_fifo = iso_video_fifo_path(session_id, role);
            writers.push(SourceIsoWriter {
                role,
                mkv_path: mkv_path.clone(),
                intended_mkv_path,
                video_fifo: video_fifo.clone(),
                video_fifo_owned: false,
                audio_fifo: role_audio_fifo(&taps, role),
                bridge: None,
                child: None,
                pid: 0,
                stderr_task: None,
                #[cfg(all(test, unix))]
                reader_resume_task: None,
            });
            crate::fifo::create_new(&video_fifo)
                .with_context(|| format!("Could not create the {} video FIFO", role.as_str()))?;
            writers
                .last_mut()
                .expect("registered writer")
                .video_fifo_owned = true;
            let audio_fifo = role_audio_fifo(&taps, role);
            let args = iso_muxer_ffmpeg_args(
                &video_fifo,
                audio_fifo.as_deref(),
                video_output,
                video.fps,
                role,
                &mkv_path,
                track_shift_ms,
            )?;
            let mut command = tokio::process::Command::new(ffmpeg_path);
            command
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let mut child = crate::process_job::spawn_owned_tokio(&mut command)
                .with_context(|| format!("Could not start the {} muxer", role.as_str()))?;
            let pid = child.id().unwrap_or_default();
            let stderr_task = child.stderr.take().map(|stderr| {
                let state = state.clone();
                let label = role.as_str();
                tokio::spawn(async move {
                    use tokio::io::AsyncBufReadExt;
                    let mut lines = tokio::io::BufReader::new(stderr).lines();
                    let mut emitted = 0;
                    while let Ok(Some(line)) = lines.next_line().await {
                        // `-progress pipe:2` is chatty; keep warnings only.
                        if line.contains('=') && !line.contains("rror") && !line.contains("arning")
                        {
                            continue;
                        }
                        if emitted < 50 {
                            emitted += 1;
                            state.emit_log("warn", format!("ISO {label} muxer: {line}"));
                        }
                    }
                })
            });
            let writer = writers.last_mut().expect("registered before spawn");
            writer.child = Some(child);
            writer.pid = pid;
            writer.stderr_task = stderr_task;
            #[cfg(all(test, unix))]
            if role == RecordingRole::Camera
                && let Ok(delay) = std::env::var("VIDEORC_SOURCE_ISO_RUNTIME_READER_DELAY_MS")
                && let Ok(delay) = delay.parse::<u64>()
            {
                // The actual owned FFmpeg reader is stopped before encoders
                // release their origin. waitpid proves the stop boundary;
                // the duration below deliberately injects a late FIFO reader.
                anyhow::ensure!(
                    unsafe { libc::kill(pid as i32, libc::SIGSTOP) } == 0,
                    "stop owned ISO reader"
                );
                let mut status = 0;
                anyhow::ensure!(
                    unsafe { libc::waitpid(pid as i32, &mut status, libc::WUNTRACED) }
                        == pid as i32
                        && libc::WIFSTOPPED(status),
                    "acknowledge stopped ISO reader"
                );
                let epoch = video_epoch.clone();
                writer.reader_resume_task = Some(tokio::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(3), async {
                        while epoch.get().is_none() {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await;
                    tokio::time::sleep(Duration::from_millis(delay.min(1000))).await;
                    unsafe {
                        libc::kill(pid as i32, libc::SIGCONT);
                    }
                }));
            }
        }
        // Bridges after every muxer exists: a bridge writer blocks on its
        // FIFO until the reader opens, and FFmpeg opens all inputs up front.
        for writer in writers.iter_mut() {
            let store = match writer.role {
                RecordingRole::Screen => frame_stores.screen.clone(),
                RecordingRole::Camera => frame_stores.camera.clone(),
                RecordingRole::Combined => unreachable!("iso_roles never yields Combined"),
            };
            // Plan 200 D2: the Camera file is the camera's own size (the leg
            // the compositor draws, fixed at arm time), at a bitrate scaled
            // by its pixels. The Screen file stays on the canvas.
            let role_video = match writer.role {
                RecordingRole::Camera => {
                    let (width, height) = frame_stores.camera_size;
                    VideoSettings {
                        width,
                        height,
                        bitrate_kbps: camera_leg_bitrate_kbps(
                            bitrate_kbps,
                            (width, height),
                            (video.width, video.height),
                            video.fps,
                        ),
                        ..video.clone()
                    }
                }
                _ => VideoSettings {
                    bitrate_kbps,
                    ..video.clone()
                },
            };
            let diagnostics_context = crate::recording::encoder_bridge_diagnostics_context(
                EncoderBridgeOutputRole::Recording,
                Some(&role_video),
                None,
                video_output,
                false,
            );
            let bridge = start_synthetic_recording_bridge(
                state.clone(),
                session_id.to_string(),
                video.fps,
                role_video.width,
                role_video.height,
                writer.video_fifo.clone(),
                Some(store),
                None,
                #[cfg(target_os = "windows")]
                None,
                #[cfg(target_os = "windows")]
                None,
                video_output,
                Some(role_video.bitrate_kbps),
                input_topology,
                false,
                diagnostics_context,
                video_epoch.clone(),
                start_barrier.clone(),
                0,
                crate::encoder_bridge::MediaFoundationStandbyUse::None,
            )
            .with_context(|| {
                format!(
                    "Could not start the {} encoder bridge",
                    writer.role.as_str()
                )
            })?;
            writer.bridge = Some(bridge);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            let roles = writers
                .iter()
                .map(|writer| writer.role.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let (camera_width, camera_height) = frame_stores.camera_size;
            state.emit_log(
                "info",
                format!(
                    "Separate source recordings armed for session {session_id}: {roles}. Camera file {camera_width}x{camera_height}."
                ),
            );
            Ok(guard)
        }
        Err(error) => Err(error),
    }
}

impl SourceIsoRuntime {
    /// Signals every ISO bridge to stop (closing its video FIFO at writer
    /// exit, which ends the muxer through `-shortest`). Non-blocking; the
    /// monitor finishes the teardown.
    pub fn request_stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        for writer in &self.writers {
            if let Some(bridge) = writer.bridge.as_ref() {
                bridge.stop();
            }
        }
    }

    pub(crate) fn request_stop_at(&self, boundary: Instant) -> Instant {
        let boundary = *self.stop_at.get_or_init(|| boundary);
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        boundary
    }

    /// Synchronous part of a partial-start abort: muxers get SIGKILL now so
    /// a dropped guard never leaks a writing FFmpeg, bridges are asked to
    /// stop, taps stop, and the partial files/FIFOs go. Bridge reaping
    /// (async) follows in `abort`.
    fn abort_sync(&mut self) {
        for writer in self.writers.iter_mut() {
            // A writer that failed before the shared start barrier returns
            // without a reply anyone reads; name it so a stalled start says
            // which file broke it (#1631).
            if let Some(failure) = writer
                .bridge
                .as_ref()
                .and_then(EncoderBridgeRecordingSession::terminal_failure)
            {
                tracing::warn!(
                    role = writer.role.as_str(),
                    failure = %failure,
                    "separate source writer failed before the take committed"
                );
            }
            if let Some(child) = writer.child.as_mut() {
                let _ = child.start_kill();
            }
            if let Some(bridge) = writer.bridge.as_ref() {
                bridge.stop();
            }
            if let Some(task) = writer.stderr_task.take() {
                task.abort();
            }
        }
        if let Some(tap) = &self.taps.microphone {
            tap.request_abort();
        }
        if let Some(tap) = &self.taps.system {
            tap.request_abort();
        }
        self.cleanup_fifos();
    }

    /// Partial-start failure: kill muxers, reap bridges, drop FIFOs.
    async fn abort(mut self, state: &AppState) {
        for writer in self.writers.iter_mut() {
            if let Some(child) = writer.child.as_mut() {
                let _ = child.start_kill();
            }
        }
        let bridges = self
            .writers
            .iter_mut()
            .filter_map(|writer| writer.bridge.take())
            .collect::<Vec<_>>();
        if let Some(batch) = begin_encoder_bridge_shutdown(bridges, ISO_BRIDGE_TEARDOWN_GRACE) {
            let _ = crate::recording::finish_recording_encoder_bridge_teardown(
                state,
                Some(batch),
                "source-iso-partial-start-failure",
            )
            .await;
        }
        #[cfg(test)]
        let mut children_reaped = true;
        for writer in self.writers.iter_mut() {
            if let Some(child) = writer.child.as_mut() {
                let reaped = matches!(
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                    Ok(Ok(_))
                );
                if !reaped {
                    state.emit_log("warn", "An aborted ISO muxer did not acknowledge termination within the cleanup deadline.");
                }
                #[cfg(test)]
                {
                    children_reaped &= reaped;
                }
            }
            if let Some(task) = writer.stderr_task.take() {
                task.abort();
            }
            // Preserve uncertain partial media: durable reservations own recovery.
        }
        self.taps.abort_all();
        self.cleanup_fifos();
        #[cfg(test)]
        if let Some(done) = self.abort_done.take() {
            let _ = done.send(children_reaped);
        }
    }

    fn cleanup_fifos(&self) {
        for writer in &self.writers {
            if writer.video_fifo_owned {
                let _ = crate::fifo::cleanup(&writer.video_fifo);
            }
            if let Some(audio_fifo) = writer.audio_fifo.as_ref() {
                let _ = crate::fifo::cleanup(audio_fifo);
            }
        }
    }

    /// Stop-path teardown, after the Combined FFmpeg exited: reap the ISO
    /// bridges (video EOF), close the PCM taps (audio EOF; the bus has
    /// already stopped writing), wait (bounded) for each muxer to flush, and
    /// report per-role outcomes for the Library rows.
    pub async fn finish(mut self, state: &AppState) -> Vec<FinishedSourceIsoRole> {
        self.request_stop();
        for (role, task) in self.supervisors.drain(..) {
            if let Err(error) = task.await {
                let message = format!(
                    "{} recording supervisor failed: {error}",
                    role.title_suffix()
                );
                let id = format!("{}-{}", self.session_id, role.as_str());
                if let Ok(finalization) = crate::storage::SessionFinalization::new(
                    &id,
                    "failed",
                    Some(chrono::Utc::now().to_rfc3339()),
                    None,
                    None,
                    &crate::diagnostics::idle_diagnostics(),
                ) {
                    let finalization =
                        finalization.with_finalization_state("failed", Some(message.clone()));
                    let _ = crate::recording::persist_finalization_or_recovery(
                        state,
                        &finalization,
                        &mut None,
                    );
                }
                state.emit_log("error", message);
            }
        }
        self.cleanup_fifos();
        crate::live_layout::reconcile_source_iso_capture_demand(state).await;
        // Role supervisors persist and register exports before completing.
        Vec::new()
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn test_owned_pids(&self) -> &[u32] {
        &self.owned_pids
    }

    fn supervise(&mut self, state: &AppState) {
        #[cfg(test)]
        {
            self.owned_pids = self.writers.iter().map(|writer| writer.pid).collect();
        }
        for writer in self.writers.drain(..) {
            let state = state.clone();
            let taps = self.taps.clone();
            let stop = self.stop.clone();
            let stop_at = self.stop_at.clone();
            let epoch = self.epoch.clone();
            let session_id = self.session_id.clone();
            let ffmpeg_path = self.ffmpeg_path.clone();
            let fps = self.fps;
            let track_shift_ms = self.track_shift_ms;
            let keep_original_media = self.keep_original_media;
            self.supervisors.push((
                writer.role,
                tokio::spawn(async move {
                    let role = supervise_role(
                        writer,
                        &state,
                        &session_id,
                        taps,
                        stop,
                        stop_at,
                        epoch,
                        fps,
                        track_shift_ms,
                        &ffmpeg_path,
                    )
                    .await;
                    let ended_at = chrono::Utc::now().to_rfc3339();
                    crate::live_layout::reconcile_source_iso_capture_demand(&state).await;
                    #[cfg(test)]
                    test_trace_teardown(&session_id, role.role, "capture-reconciled");
                    #[cfg(test)]
                    let traced_role = role.role;
                    commit_finished_source_iso_roles(
                        &state,
                        &session_id,
                        vec![role],
                        &ffmpeg_path,
                        &ended_at,
                        None,
                        keep_original_media,
                    );
                    #[cfg(test)]
                    test_trace_teardown(&session_id, traced_role, "role-committed");
                }),
            ));
        }
    }
}

impl Drop for SourceIsoRuntime {
    fn drop(&mut self) {
        // Detached supervisors retain their own state/taps/children and finish
        // bounded cleanup even if the active owner is cancelled while stopping.
        self.request_stop();
    }
}

impl Drop for SourceIsoWriter {
    fn drop(&mut self) {
        #[cfg(all(test, unix))]
        if let Some(task) = self.reader_resume_task.take() {
            task.abort();
        }
        if let Some(bridge) = self.bridge.as_ref() {
            bridge.stop();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                });
            }
        }
    }
}

fn role_audio_tap(taps: &SourceAudioTaps, role: RecordingRole) -> Option<&SourceAudioTap> {
    match role {
        RecordingRole::Camera => taps.microphone.as_ref(),
        RecordingRole::Screen => taps.system.as_ref(),
        RecordingRole::Combined => None,
    }
}

pub(crate) fn source_iso_audio_boundary_frames(
    role: RecordingRole,
    elapsed: Duration,
    track_shift_ms: i32,
) -> u64 {
    let buffered_delay = if role == RecordingRole::Screen {
        Duration::from_millis(track_shift_ms.saturating_neg().max(0) as u64)
    } else {
        Duration::ZERO
    };
    // Match the bus's sample-end boundary exactly, including its partial last
    // sample. Video cadence is not an allowance for discarding captured PCM.
    ((elapsed + buffered_delay).as_nanos() * 48_000).div_ceil(1_000_000_000) as u64
}

pub(crate) async fn wait_for_source_iso_audio_boundary(
    tap: &SourceAudioTap,
    required_frames: u64,
) -> std::result::Result<(), String> {
    tap.end_at_frame(required_frames);
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut readiness = tokio::time::interval(Duration::from_millis(5));
        while tap.offered_frames() < required_frames {
            if let Some(error) = tap.terminal_failure() {
                return Err(error);
            }
            readiness.tick().await;
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| {
        Err("Audio bus ended before the role's required stop samples arrived".into())
    })
}

#[allow(clippy::too_many_arguments)]
async fn supervise_role(
    mut writer: SourceIsoWriter,
    state: &AppState,
    session_id: &str,
    taps: Arc<SourceAudioTaps>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    stop_at: Arc<std::sync::OnceLock<Instant>>,
    epoch: Arc<std::sync::OnceLock<Instant>>,
    fps: u32,
    track_shift_ms: i32,
    ffmpeg_path: &str,
) -> FinishedSourceIsoRole {
    let mut failure = None;
    let mut end_reason = None;
    let mut early_end = None;
    let mut ended_at = None;
    // Plan 198: the recovery latch is process-global and outlives sessions.
    // An incident already latched when this take armed is not a failure of
    // the take (Combined records the same source regardless); only a new
    // incident that exhausts recovery may end this role's file.
    let armed_recovery_epoch = state
        .capture_recovery
        .lock()
        .await
        .terminal_incident_epoch();
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    loop {
        tick.tick().await;
        #[cfg(test)]
        if writer.role == RecordingRole::Camera
            && epoch
                .get()
                .is_some_and(|origin| origin.elapsed() > Duration::from_secs(1))
        {
            match std::env::var("VIDEORC_SOURCE_ISO_RUNTIME_FAILURE").as_deref() {
                Ok("bridge") => {
                    if let Some(bridge) = writer.bridge.as_ref() {
                        bridge.test_terminal_failure(
                            "Injected ISO encoder failure after real encoded frames",
                        );
                    }
                }
                Ok("early-eof") => {
                    if let Some(bridge) = writer.bridge.as_ref() {
                        bridge.stop();
                    }
                }
                _ => {}
            }
        }
        // Inspect failure before Stop so a simultaneous Stop cannot erase it.
        if let Some(error) = writer
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.terminal_failure())
        {
            failure = Some(format!(
                "{} encoder failed: {error}",
                writer.role.title_suffix()
            ));
            break;
        }
        // W135: Stop reached a file that is still catching up. Its encoder asks
        // the same question; the first answer counts for both.
        if stop.load(std::sync::atomic::Ordering::Acquire)
            && let Some(bridge) = writer.bridge.as_ref()
        {
            bridge.shed_source_iso_if_late_at_stop();
        }
        // Plan 200 D1: the separate files were shed so Combined keeps up.
        // Checked before the muxer and the tap: a shed writer closes its
        // FIFO at its own last tick, and that clean end is not a failure.
        if let Some(boundary) = writer
            .bridge
            .as_ref()
            .and_then(EncoderBridgeRecordingSession::source_iso_shed_frames)
            .zip(epoch.get().copied())
            .map(|(frames, origin)| {
                crate::compositor::source_iso_batch::source_iso_frame_boundary(origin, fps, frames)
            })
            .filter(|boundary| stop_at.get().is_none_or(|stop_at| boundary <= stop_at))
        {
            if let Some(kept) = writer
                .bridge
                .as_ref()
                .and_then(EncoderBridgeRecordingSession::claim_source_iso_shed_report)
            {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Warn,
                    HEALTH_SHED,
                    &shed_message(kept, fps, !stop.load(std::sync::atomic::Ordering::Acquire)),
                );
            }
            ended_at = Some(boundary);
            early_end = Some(SourceIsoEarlyEnd::Shed);
            end_reason = Some(SourceIsoEarlyEnd::Shed.reason(writer.role));
            break;
        }
        if let Some(error) =
            role_audio_tap(&taps, writer.role).and_then(SourceAudioTap::terminal_failure)
        {
            failure = Some(format!(
                "{} audio failed: {error}",
                writer.role.title_suffix()
            ));
            break;
        }
        if let Some(child) = writer.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) if !stop.load(std::sync::atomic::Ordering::Acquire) => {
                    failure = Some(format!(
                        "{} muxer exited before Stop ({status})",
                        writer.role.title_suffix()
                    ));
                    break;
                }
                Err(error) => {
                    failure = Some(format!(
                        "{} muxer failed: {error}",
                        writer.role.title_suffix()
                    ));
                    break;
                }
                _ => {}
            }
        }
        let source_snapshot = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshot(session_id)
            .ok();
        if let Some(snapshot) = source_snapshot
            .as_ref()
            .filter(|snapshot| snapshot.pending.is_none())
        {
            let source_key = match writer.role {
                RecordingRole::Camera => snapshot
                    .confirmed
                    .camera_id
                    .as_ref()
                    .map(crate::source_registry::SourceKey::camera),
                RecordingRole::Screen => snapshot
                    .confirmed
                    .window_id
                    .as_ref()
                    .map(crate::source_registry::SourceKey::window)
                    .or_else(|| {
                        snapshot
                            .confirmed
                            .screen_id
                            .as_ref()
                            .map(crate::source_registry::SourceKey::screen)
                    }),
                RecordingRole::Combined => None,
            };
            let terminal = source_key.as_ref().is_some_and(|key| {
                state.capture_recovery.try_lock().is_ok_and(|recovery| {
                    recovery.source_failed_after_recovery_since(key, armed_recovery_epoch)
                })
            });
            if terminal {
                failure = Some(format!(
                    "{} capture failed after source recovery",
                    writer.role.title_suffix()
                ));
                break;
            }
        }
        let removed = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .source_removed_at(session_id, writer.role == RecordingRole::Camera);
        if let Some(boundary) =
            removed.filter(|removed_at| stop_at.get().is_none_or(|stop_at| removed_at <= stop_at))
        {
            ended_at = Some(boundary);
            early_end = Some(SourceIsoEarlyEnd::SourceRemoved);
            end_reason = Some(SourceIsoEarlyEnd::SourceRemoved.reason(writer.role));
            break;
        }
        // A committed removal keeps its earlier boundary even when Stop was
        // requested before this supervisor's next observation.
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            ended_at = stop_at.get().copied();
            break;
        }
    }
    if let Some(reason) = failure.as_ref() {
        let _ = crate::recording::emit_health_event(
            state,
            Some(session_id),
            crate::protocol::HealthLevel::Warn,
            HEALTH_ROLE_FAILED,
            reason,
        );
    }
    // Later steps only fill an empty failure, so a live report stays the
    // role's final reason and the commit does not repeat it.
    let failure_reported = failure.is_some();
    #[cfg(test)]
    test_trace_teardown(session_id, writer.role, "boundary-observed");
    let elapsed = epoch.get().map(|epoch| {
        ended_at
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(*epoch)
    });
    let duration_ms = elapsed.map(|elapsed| elapsed.as_millis() as i64);
    if let Some(bridge) = writer.bridge.as_ref() {
        if failure.is_none()
            && let Some(boundary) = ended_at
        {
            bridge.stop_at(boundary);
        } else {
            bridge.stop();
        }
    }
    // The bus intentionally trails capture by its playout delay. Keep this
    // role's tap open until the real samples covering its source boundary have
    // arrived; closing at Stop would replace the last ~150ms with apad silence.
    if failure.is_none()
        && let (Some(tap), Some(elapsed)) = (role_audio_tap(&taps, writer.role), elapsed)
    {
        let required_frames =
            source_iso_audio_boundary_frames(writer.role, elapsed, track_shift_ms);
        if let Err(error) = wait_for_source_iso_audio_boundary(tap, required_frames).await {
            failure.get_or_insert(error);
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, writer.role, "after-audio-coverage");
    let role = writer.role;
    let closing_taps = taps.clone();
    let tap_close = tokio::task::spawn_blocking(move || match role {
        RecordingRole::Camera => closing_taps.microphone.as_ref().map(SourceAudioTap::close),
        RecordingRole::Screen => closing_taps.system.as_ref().map(SourceAudioTap::close),
        RecordingRole::Combined => None,
    });
    if let Some(bridge) = writer.bridge.take() {
        let report = tokio::task::spawn_blocking(move || {
            bridge.stop_and_reap_until(Instant::now() + ISO_BRIDGE_TEARDOWN_GRACE)
        })
        .await;
        match report {
            Ok(mut report) => {
                crate::encoder_bridge::apply_unapplied_final_writer_events(
                    state,
                    std::slice::from_mut(&mut report),
                )
                .await;
                if let Some(error) = report.terminal_failure {
                    failure.get_or_insert(error);
                }
                if !report.reaped {
                    failure.get_or_insert("Encoder writer could not be reaped".into());
                }
            }
            Err(error) => {
                failure.get_or_insert(format!("Encoder teardown failed: {error}"));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-bridge-reap");
    if let Err(error) = tap_close.await {
        failure.get_or_insert(format!("Audio teardown failed: {error}"));
    }
    if let Some(error) =
        role_audio_tap(&taps, writer.role).and_then(SourceAudioTap::terminal_failure)
    {
        failure.get_or_insert(error);
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-audio-close");
    let mut muxer_exit_code = None;
    if let Some(child) = writer.child.as_mut() {
        match tokio::time::timeout(ISO_MUXER_EXIT_GRACE, child.wait()).await {
            Ok(Ok(status)) if status.success() => {
                muxer_exit_code = status.code();
            }
            Ok(Ok(status)) => {
                muxer_exit_code = status.code();
                failure.get_or_insert(format!(
                    "{} muxer exited with {status}",
                    role.title_suffix()
                ));
            }
            Ok(Err(error)) => {
                failure.get_or_insert(format!(
                    "Could not reap {} muxer: {error}",
                    role.title_suffix()
                ));
            }
            Err(_) => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                failure.get_or_insert(format!(
                    "{} muxer exceeded its stop deadline",
                    role.title_suffix()
                ));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-muxer-reap");
    if let Some(task) = writer.stderr_task.take() {
        task.abort();
    }
    if writer.video_fifo_owned {
        let _ = crate::fifo::cleanup(&writer.video_fifo);
    }
    if let Some(path) = &writer.audio_fifo {
        let _ = crate::fifo::cleanup(path);
    }
    if failure.is_none() {
        let actual = tokio::time::timeout(
            Duration::from_secs(5),
            crate::session_ops::probe_duration_ms(ffmpeg_path, &writer.mkv_path),
        )
        .await;
        match actual {
            Ok(Some(actual))
                if actual > 0 && duration_ms.is_none_or(|expected| actual + 250 >= expected) => {}
            Ok(Some(actual)) => {
                failure = Some(format!(
                    "{} artifact ended at {actual}ms, before its expected {}ms boundary",
                    role.title_suffix(),
                    duration_ms.unwrap_or_default()
                ));
            }
            _ => {
                failure = Some(format!(
                    "{} artifact duration could not be verified",
                    role.title_suffix()
                ));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-duration-probe");
    // Bind closed content before any publication-path change. A crash between
    // no-replace rename publication and DB commit still has the same durable object.
    if let Err(error) = state
        .database
        .bind_source_iso_capture(&format!("{session_id}-{}", role.as_str()), &writer.mkv_path)
    {
        failure.get_or_insert(format!(
            "Could not bind {} recovery media: {error}",
            role.title_suffix()
        ));
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-ownership-bind");
    // Publish without replacement, then bind the exact created object to its
    // durable row. Failed media stays at its private capture path for recovery.
    if failure.is_none() {
        let publish = crate::storage::capture_session_file_bound_identity(&writer.mkv_path)
            .and_then(|identity| identity.context("Closed ISO identity"))
            .and_then(|identity| {
                crate::session_ops::publish_identity_bound_session_file(
                    &writer.mkv_path,
                    &writer.intended_mkv_path,
                    &identity,
                )
            });
        match publish {
            Ok(()) => {
                let capture_path = writer.mkv_path.clone();
                writer.mkv_path = writer.intended_mkv_path.clone();
                if let Err(error) = state.database.set_source_iso_capture_path(
                    &format!("{session_id}-{}", role.as_str()),
                    &writer.mkv_path,
                ) {
                    failure = Some(format!(
                        "Could not persist published {} path: {error}",
                        role.title_suffix()
                    ));
                    writer.mkv_path = capture_path;
                } else {
                    if let Some(parent) = capture_path.parent() {
                        let _ = std::fs::remove_dir(parent);
                    }
                }
            }
            Err(error) => {
                failure = Some(format!(
                    "Could not publish {} without replacing another file: {error}",
                    role.title_suffix()
                ));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, role, "after-publication");
    if let Some(reason) = end_reason.as_ref() {
        let early_end = early_end.unwrap_or(SourceIsoEarlyEnd::SourceRemoved);
        // A shed already raised the take's one notice (plan 200 D1).
        if early_end == SourceIsoEarlyEnd::SourceRemoved {
            let _ = crate::recording::emit_health_event(
                state,
                Some(session_id),
                crate::protocol::HealthLevel::Warn,
                "separate-source-recordings-source-removed",
                reason,
            );
        }
        let _ = state.database.add_session_log(
            &format!("{session_id}-{}", role.as_str()),
            crate::protocol::HealthLevel::Warn,
            early_end.outcome(),
            reason,
            None,
        );
    }
    FinishedSourceIsoRole {
        role,
        mkv_path: writer.mkv_path.clone(),
        outcome: failure.map_or(Ok(()), Err),
        duration_ms,
        fps,
        end_reason,
        early_end,
        expect_audio: role_audio_tap(&taps, role).is_some(),
        muxer_exit_code,
        failure_reported,
    }
}

/// Holds a started runtime until the session commits it into
/// `ActiveRecording`. Any exit before `commit` (an error branch that returns
/// early, or the start future being cancelled mid-await) aborts the writers
/// from `Drop`: muxers are killed synchronously and the bridge reap runs on
/// the process runtime, so no ISO FFmpeg or partial file outlives a failed
/// start. Explicit abort calls on each error branch alone would not cover
/// cancellation.
pub struct SourceIsoStartGuard {
    runtime: Option<SourceIsoRuntime>,
    state: AppState,
}

#[cfg(test)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only the macOS ISO runtime test reads it
pub(crate) struct SourceIsoStartReceipt {
    pub pids: Vec<u32>,
    pub fifos: Vec<PathBuf>,
    pub reaped: tokio::sync::oneshot::Receiver<bool>,
}
#[cfg(all(test, target_os = "macos"))]
struct SourceIsoStartPause {
    point: String,
    entered: tokio::sync::oneshot::Sender<SourceIsoStartReceipt>,
}
#[cfg(all(test, target_os = "macos"))]
static SOURCE_ISO_START_PAUSE: std::sync::Mutex<Option<SourceIsoStartPause>> =
    std::sync::Mutex::new(None);
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_pause_next_source_iso_start(
    point: &str,
) -> tokio::sync::oneshot::Receiver<SourceIsoStartReceipt> {
    let (entered, receipt) = tokio::sync::oneshot::channel();
    *SOURCE_ISO_START_PAUSE.lock().unwrap() = Some(SourceIsoStartPause {
        point: point.into(),
        entered,
    });
    receipt
}

impl SourceIsoStartGuard {
    pub fn new(runtime: SourceIsoRuntime, state: &AppState) -> Self {
        Self {
            runtime: Some(runtime),
            state: state.clone(),
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) async fn test_pause(&mut self, point: &str, combined_pid: u32) {
        let pause = {
            let mut slot = SOURCE_ISO_START_PAUSE.lock().unwrap();
            if slot.as_ref().is_some_and(|pause| {
                pause.point == point || (pause.point == "precommit-failure" && point == "precommit")
            }) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            let runtime = self.runtime.as_mut().expect("armed runtime");
            let (done, reaped) = tokio::sync::oneshot::channel();
            runtime.abort_done = Some(done);
            let mut pids = vec![combined_pid];
            pids.extend(runtime.writers.iter().map(|writer| writer.pid));
            let fifos = runtime
                .writers
                .iter()
                .flat_map(|writer| {
                    std::iter::once(writer.video_fifo.clone()).chain(writer.audio_fifo.clone())
                })
                .collect();
            let _ = pause.entered.send(SourceIsoStartReceipt {
                pids,
                fifos,
                reaped,
            });
            if pause.point == "precommit-failure" {
                runtime
                    .writers
                    .iter()
                    .find(|writer| writer.role == RecordingRole::Camera)
                    .and_then(|writer| writer.bridge.as_ref())
                    .expect("armed Camera bridge")
                    .test_terminal_failure("Injected known ISO failure at precommit");
                return;
            }
            std::future::pending::<()>().await;
        }
    }

    /// Synchronous final check: no await may separate this from ownership
    /// transfer into ActiveRecording. Known startup failures fail the take.
    pub(crate) fn validate_health(&mut self) -> Result<()> {
        let runtime = self.runtime.as_mut().expect("armed guard");
        for writer in &mut runtime.writers {
            if let Some(error) = role_audio_tap(&runtime.taps, writer.role)
                .and_then(SourceAudioTap::terminal_failure)
            {
                bail!(
                    "{} audio tap failed during startup: {error}",
                    writer.role.title_suffix()
                );
            }
            if let Some(error) = writer
                .bridge
                .as_ref()
                .and_then(EncoderBridgeRecordingSession::terminal_failure)
            {
                bail!(
                    "{} encoder failed during startup: {error}",
                    writer.role.title_suffix()
                );
            }
            if let Some(child) = writer.child.as_mut()
                && let Some(status) = child
                    .try_wait()
                    .context("Inspect ISO muxer before startup commit")?
            {
                bail!(
                    "{} muxer exited during startup ({status})",
                    writer.role.title_suffix()
                );
            }
        }
        Ok(())
    }

    pub async fn wait_until_ready(&mut self) -> Result<()> {
        self.validate_health()?;
        for writer in &mut self.runtime.as_mut().expect("armed guard").writers {
            if let Some(bridge) = writer.bridge.as_mut() {
                bridge.wait_until_ready().await?;
            }
        }
        self.validate_health()
    }

    /// Ownership transfer: the session now owns stop/finish.
    pub fn commit(mut self) -> SourceIsoRuntime {
        let mut runtime = self
            .runtime
            .take()
            .expect("SourceIsoStartGuard committed twice");
        runtime.supervise(&self.state);
        runtime
    }
}

impl Drop for SourceIsoStartGuard {
    fn drop(&mut self) {
        let Some(mut runtime) = self.runtime.take() else {
            return;
        };
        self.state.emit_log(
            "warn",
            "Separate source recordings were started but the session did not commit; aborting the ISO writers.",
        );
        runtime.abort_sync();
        // The bridge reap and child wait are async; outside a runtime the
        // synchronous kill above is the whole cleanup (Drop must not panic).
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let state = self.state.clone();
            handle.spawn(async move { runtime.abort(&state).await });
        }
    }
}

/// Advances already-reserved ISO rows and queues their MKV→MP4 finalization.
/// Role supervisors call this independently; the monitor also uses it for
/// any roles returned during session teardown.
pub fn commit_finished_source_iso_roles(
    state: &AppState,
    combined_session_id: &str,
    finished: Vec<FinishedSourceIsoRole>,
    ffmpeg_path: &str,
    ended_at: &str,
    wall_duration_ms: Option<i64>,
    keep_original_media: bool,
) {
    if finished.is_empty() {
        return;
    }
    if let Err(error) = state.database.set_session_take_role(
        combined_session_id,
        combined_session_id,
        RecordingRole::Combined.as_str(),
    ) {
        state.emit_log(
            "warn",
            format!("Could not tag the Combined row with its take: {error:#}"),
        );
    }
    for role in finished {
        let wall_duration_ms = role.duration_ms.or(wall_duration_ms);
        let iso_session_id = format!("{combined_session_id}-{}", role.role.as_str());
        let mkv_exists = role.mkv_path.exists();
        let (status, finalization_state, finalization_error) = match (&role.outcome, mkv_exists) {
            (Ok(()), true) => (
                "completed",
                crate::recording_finalization::FINALIZATION_STATE_FINALIZING,
                None,
            ),
            (Ok(()), false) => (
                "failed",
                crate::recording_finalization::FINALIZATION_STATE_FAILED,
                Some(format!(
                    "{} file was missing after Stop.",
                    role.role.title_suffix()
                )),
            ),
            (Err(reason), _) => (
                if mkv_exists { "completed" } else { "failed" },
                crate::recording_finalization::FINALIZATION_STATE_FAILED,
                Some(reason.clone()),
            ),
        };
        let mut diagnostics = crate::diagnostics::idle_diagnostics();
        diagnostics.target_fps = Some(f64::from(role.fps));
        // Preserve the stop cause alongside the row even after a restart.
        let finalization = crate::storage::SessionFinalization::new(
            &iso_session_id,
            status,
            Some(ended_at.to_string()),
            None,
            wall_duration_ms,
            &diagnostics,
        )
        .map(|mut finalization| {
            let mut json: serde_json::Value =
                serde_json::from_str(&finalization.diagnostics_json).unwrap_or_default();
            json["sourceIsoExpectedAudio"] = serde_json::json!(role.expect_audio);
            json["sourceIsoMuxerExitCode"] = serde_json::json!(role.muxer_exit_code);
            if let Some(reason) = role.end_reason.as_ref() {
                json["sourceIsoEndReason"] = serde_json::json!(reason);
                json["sourceIsoOutcome"] = serde_json::json!(
                    role.early_end
                        .unwrap_or(SourceIsoEarlyEnd::SourceRemoved)
                        .outcome()
                );
                json["sourceIsoEndOffsetMs"] = serde_json::json!(wall_duration_ms);
            }
            finalization.diagnostics_json = json.to_string();
            finalization.with_finalization_state(finalization_state, finalization_error.clone())
        });
        let persisted = finalization
            .map_err(|error| error.to_string())
            .and_then(|finalization| {
                crate::recording::persist_finalization_or_recovery(state, &finalization, &mut None)
            });
        if let Err(error) = persisted {
            state.emit_log(
                "warn",
                format!(
                    "Could not save the {} recording row for {}: {error:#}",
                    role.role.as_str(),
                    role.mkv_path.display()
                ),
            );
            continue;
        }
        if let Some(reason) = finalization_error {
            if !(role.failure_reported && role.outcome.is_err()) {
                // The event rides the Combined session, so it names its file
                // (the Studio's toast reads the role from it).
                let suffix = role.role.title_suffix();
                let message = if reason.starts_with(suffix) {
                    reason
                } else {
                    format!("{suffix} file: {reason}")
                };
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(combined_session_id),
                    crate::protocol::HealthLevel::Warn,
                    HEALTH_ROLE_FAILED,
                    &message,
                );
            }
            continue;
        }
        let output_ownership = crate::storage::capture_session_file_bound_identity(&role.mkv_path)
            .ok()
            .flatten();
        let export_permit = state.ffmpeg_work.begin_background_export();
        let control = state.recording_finalization.register(&iso_session_id);
        crate::recording_finalization::emit_finalization_event(
            state,
            &iso_session_id,
            crate::protocol::RecordingFinalizationState::Finalizing,
            crate::recording_finalization::FinalizationEventDetail {
                progress_percent: Some(0),
                output_path: Some(role.mkv_path.display().to_string()),
                ..Default::default()
            },
        );
        tokio::spawn(crate::recording::run_recording_finalization_job(
            state.clone(),
            crate::recording::PendingRecordingFinalizationJob {
                request: crate::recording::RecordingFinalizationRequest {
                    session_id: iso_session_id,
                    ffmpeg_path: ffmpeg_path.to_string(),
                    input_mkv: role.mkv_path,
                    output_ownership,
                    keep_original_media,
                    ended_at: ended_at.to_string(),
                    wall_duration_ms,
                    final_diagnostics: diagnostics,
                    finalized_caption_artifact: None,
                    captioned_copy_requested: false,
                    post_recording_gate: Some(crate::recording::PostRecordingGate {
                        intended_fps: Some(f64::from(role.fps)),
                        expect_audio: role.expect_audio,
                        // An ISO file shows its own camera or screen.
                        still_by_design: false,
                    }),
                    pipeline_reported_freezes: false,
                    // The Screen and Camera files keep the plain rule (B7).
                    still_source: None,
                },
                control,
                export_permit,
            },
        ));
    }
    let _ = crate::recording::emit_health_event(
        state,
        Some(combined_session_id),
        crate::protocol::HealthLevel::Info,
        HEALTH_FINISHED,
        "Separate source recording writers ended; each Library file shows its export or recovery status.",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        AudioSettings, LayoutPreset, OutputSettings, RtmpPreset, RtmpSettings,
        SeparateSourceRecordingsSettings, SourceSelection, StartSessionParams, VideoPreset,
        VideoSettings, default_layout_settings,
    };

    fn test_state() -> AppState {
        let (events, _) = tokio::sync::broadcast::channel(64);
        AppState::new(
            "test".into(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        )
    }

    #[test]
    fn the_shed_notice_names_each_file_with_its_real_end() {
        let say = |screen, camera, recording| {
            shed_message(
                crate::encoder_bridge::SourceIsoShedFrames { screen, camera },
                30,
                recording,
            )
        };
        assert_eq!(
            say(Some(120), Some(149), true),
            "Your computer couldn't keep up. The separate files end at 0:04. Your main recording keeps going."
        );
        assert_eq!(
            say(Some(119), Some(120), true),
            "Your computer couldn't keep up. The Screen file ends at 0:03 and the Camera file at 0:04. Your main recording keeps going."
        );
        assert_eq!(
            say(Some(120), None, true),
            "Your computer couldn't keep up. The Screen file ends at 0:04. Your main recording keeps going."
        );
        assert_eq!(
            say(None, Some(111_750), false),
            "Your computer couldn't keep up. The Camera file ends at 1:02:05."
        );
        assert_eq!(
            say(None, None, true),
            "Your computer couldn't keep up. Your main recording keeps going."
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn source_iso_constructor_retains_foreign_fifo_and_cleans_failed_directory_reservation() {
        for reserve in [false, true] {
            let state = test_state();
            let params = base_params();
            let id = format!("iso-constructor-{}", uuid::Uuid::new_v4());
            let directory = std::env::temp_dir().join(&id);
            std::fs::create_dir(&directory).unwrap();
            let combined = directory.join("take.mkv");
            state
                .database
                .create_session(&crate::storage::NewSession {
                    id: id.clone(),
                    title: "Constructor failure".into(),
                    started_at: chrono::Utc::now().to_rfc3339(),
                    mode: "record".into(),
                    output_path: Some(combined.display().to_string()),
                    container: Some("mkv".into()),
                    stream_preset: None,
                    sources: params.sources.clone(),
                    layout: params.layout.clone(),
                    output: params.output.clone(),
                })
                .unwrap();
            if reserve {
                state
                    .database
                    .reserve_source_iso_sessions(
                        &id,
                        &[
                            (
                                "screen",
                                "Screen",
                                recording_role_mkv_path(&combined, RecordingRole::Screen)
                                    .display()
                                    .to_string(),
                            ),
                            (
                                "camera",
                                "Camera",
                                recording_role_mkv_path(&combined, RecordingRole::Camera)
                                    .display()
                                    .to_string(),
                            ),
                        ],
                    )
                    .unwrap();
            }
            let foreign = iso_video_fifo_path(&id, RecordingRole::Screen);
            std::fs::write(&foreign, b"foreign FIFO pathname").unwrap();
            let result = start_source_iso_writers(
                SourceIsoStartParams {
                    state: &state,
                    session_id: &id,
                    plan: SourceIsoPlan::from_settings(
                        params.output.separate_source_recordings.as_ref().unwrap(),
                    )
                    .unwrap(),
                    combined_mkv_path: &combined,
                    ffmpeg_path: "must-never-spawn",
                    video: &params.output.video,
                    video_output: EncoderBridgeVideoOutput::RawYuv420p,
                    frame_stores: CompositorSourceIsoFrameStores {
                        batches: Arc::new(
                            crate::compositor::source_iso_batch::SourceIsoBatchStore::default(),
                        ),
                        screen: Arc::new(std::sync::Mutex::new(
                            crate::frame_store::FrameStore::new(2),
                        )),
                        camera: Arc::new(std::sync::Mutex::new(
                            crate::frame_store::FrameStore::new(2),
                        )),
                        camera_size: (params.output.video.width, params.output.video.height),
                    },
                    video_epoch: Arc::new(Default::default()),
                    bitrate_kbps: 8000,
                    input_topology: Default::default(),
                    track_shift_ms: 0,
                    keep_original_media: true,
                    start_barrier: None,
                },
                Arc::new(SourceAudioTaps::default()),
            );
            assert!(result.is_err());
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign FIFO pathname");
            if !reserve {
                assert_eq!(
                    std::fs::read_dir(&directory).unwrap().count(),
                    0,
                    "failed DB reservation leaves no private directory"
                );
            }
            tokio::task::yield_now().await;
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign FIFO pathname");
            std::fs::remove_file(foreign).unwrap();
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_iso_second_tap_creation_failure_retires_first_without_deleting_collision() {
        let id = format!("tap-failure-{}", uuid::Uuid::new_v4());
        let screen = iso_audio_fifo_path(&id, RecordingRole::Screen);
        let camera = iso_audio_fifo_path(&id, RecordingRole::Camera);
        std::fs::write(&camera, b"foreign file").unwrap();
        let plan = SourceIsoPlan {
            keep_combined: true,
            roles: vec![RecordingRole::Screen, RecordingRole::Camera],
        };
        assert!(prepare_source_audio_taps(&id, &plan).is_err());
        assert!(!screen.exists());
        assert_eq!(std::fs::read(&camera).unwrap(), b"foreign file");
        std::fs::remove_file(camera).unwrap();
    }

    #[test]
    fn source_iso_child_process_fixture() {
        if std::env::var_os("VIDEORC_ISO_CHILD_FIXTURE").is_none() {
            return;
        }
        use std::io::{Read, Write};
        println!("ISO_CHILD_READY");
        std::io::stdout().flush().unwrap();
        let mut bytes = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut bytes);
        std::process::exit(0);
    }

    async fn fixture_child() -> tokio::process::Child {
        use tokio::io::AsyncBufReadExt;
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "source_iso::tests::source_iso_child_process_fixture",
                "--nocapture",
            ])
            .env("VIDEORC_ISO_CHILD_FIXTURE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(line) = lines.next_line().await? {
                if line == "ISO_CHILD_READY" {
                    return Ok::<_, std::io::Error>(());
                }
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "fixture ended before readiness",
            ))
        })
        .await;
        if !matches!(ready, Ok(Ok(()))) {
            let _ = child.start_kill();
            let reaped = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            assert!(
                matches!(reaped, Ok(Ok(_))),
                "fixture child reaped after readiness failure"
            );
        }
        ready
            .expect("bounded child readiness")
            .expect("explicit child readiness");
        child
    }

    #[tokio::test]
    async fn source_iso_guard_cancellation_reaps_owned_child_and_bridge() {
        let state = test_state();
        let child = fixture_child().await;
        let (bridge, stopped, release) = EncoderBridgeRecordingSession::blocked_for_lifecycle_test(
            "source-iso-cancellation",
            EncoderBridgeOutputRole::Recording,
        );
        let (done, finished) = tokio::sync::oneshot::channel();
        let runtime = SourceIsoRuntime {
            writers: vec![SourceIsoWriter {
                role: RecordingRole::Screen,
                mkv_path: PathBuf::from("/nonexistent-iso-owned-file"),
                intended_mkv_path: PathBuf::from("/nonexistent-iso-public-file"),
                video_fifo: crate::fifo::transport_path(&format!(
                    "absent-{}",
                    uuid::Uuid::new_v4()
                )),
                video_fifo_owned: false,
                audio_fifo: None,
                bridge: Some(bridge),
                pid: child.id().unwrap(),
                child: Some(child),
                stderr_task: None,
                #[cfg(all(test, unix))]
                reader_resume_task: None,
            }],
            taps: Arc::new(SourceAudioTaps::default()),
            session_id: "source-iso-cancellation".into(),
            ffmpeg_path: "ffmpeg".into(),
            fps: 30,
            track_shift_ms: 0,
            epoch: Arc::new(Default::default()),
            keep_original_media: true,
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            stop_at: Arc::new(std::sync::OnceLock::new()),
            supervisors: Vec::new(),
            abort_done: Some(done),
            owned_pids: Vec::new(),
        };
        let guard = SourceIsoStartGuard::new(runtime, &state);
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = guard;
            let _ = entered.send(());
            std::future::pending::<()>().await;
        });
        waiting.await.unwrap();
        task.abort();
        let _ = task.await;
        let signalled = stopped.load(std::sync::atomic::Ordering::Acquire);
        release.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), finished)
                .await
                .expect("bounded owned cleanup")
                .unwrap(),
            "every child wait must acknowledge reaping"
        );
        assert!(signalled, "cancellation synchronously stopped bridge");
    }

    #[test]
    fn residual_audio_shift_is_applied_without_source_processing() {
        assert_eq!(
            iso_audio_timing_filter(-120).as_deref(),
            Some("atrim=start=0.120,asetpts=PTS-STARTPTS")
        );
        assert_eq!(iso_audio_timing_filter(0), None);
        assert_eq!(
            iso_audio_timing_filter(120).as_deref(),
            Some("adelay=120:all=1")
        );
        assert_eq!(
            iso_audio_timing_filter(-500).as_deref(),
            Some("atrim=start=0.500,asetpts=PTS-STARTPTS")
        );
    }

    #[test]
    fn source_iso_pcm_packet_bound_preserves_shift_and_aac_stream_filters() {
        let filter = "atrim=start=0.120,asetpts=PTS-STARTPTS,aresample=async=1:first_pts=0,apad";
        let mut args = [
            "-af",
            filter,
            "-c:a",
            "pcm_s16le",
            "out.mkv",
            "-af",
            filter,
            "-c:a",
            "aac",
            "rtmp://stream",
        ]
        .map(String::from);
        bound_combined_iso_pcm_packets(&mut args);
        assert_eq!(args[1], format!("{filter},{ISO_PCM_PACKET_FILTER}"));
        assert_eq!(args[6], filter);
    }

    #[test]
    fn combined_output_metadata_keeps_internal_audio_identity() {
        let mut args = vec![
            "-metadata:s:a:0".into(),
            "title=Microphone".into(),
            "out.mkv".into(),
        ];
        stamp_combined_audio_metadata(&mut args);
        assert_eq!(
            args,
            [
                "-metadata:s:a:0",
                "title=Mix",
                "-metadata:s:a:0",
                "handler_name=Mix",
                "out.mkv"
            ]
        );
    }

    fn base_params() -> StartSessionParams {
        let mut layout = default_layout_settings();
        layout.layout_preset = LayoutPreset::ScreenCamera;
        StartSessionParams {
            replay: None,
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: Some("screen:1".into()),
                window_id: None,
                camera_id: Some("camera:1".into()),
                microphone_id: None,
                test_pattern: false,
            },
            layout,
            scene: None,
            output: OutputSettings {
                record_enabled: true,
                stream_enabled: false,
                output_directory: None,
                ffmpeg_path: None,
                keep_original_mkv: false,
                separate_source_recordings: Some(SeparateSourceRecordingsSettings {
                    enabled: true,
                    keep_combined: true,
                }),
                video: VideoSettings {
                    preset: VideoPreset::Tutorial1080p30,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 8000,
                },
                rtmp: RtmpSettings {
                    preset: RtmpPreset::Custom,
                    server_url: String::new(),
                    stream_key: String::new(),
                },
            },
            audio: AudioSettings::default(),
            streaming: None,
            captions: None,
            simulcast: None,
            requested_at_ms: None,
            purpose: Default::default(),
        }
    }

    #[test]
    fn disabled_iso_always_validates() {
        let mut params = base_params();
        params.output.separate_source_recordings = Some(SeparateSourceRecordingsSettings {
            enabled: false,
            keep_combined: true,
        });
        params.sources.camera_id = None;
        assert!(validate_separate_source_recordings_on(&params, true).is_ok());
    }

    #[test]
    fn iso_requires_local_recording() {
        let mut params = base_params();
        params.output.record_enabled = false;
        let err = validate_separate_source_recordings_on(&params, true)
            .expect_err("must refuse")
            .to_string();
        assert!(err.contains(REFUSAL_RECORD_DISABLED), "{err}");
    }

    #[test]
    fn iso_requires_camera() {
        let mut params = base_params();
        params.sources.camera_id = None;
        let err = validate_separate_source_recordings_on(&params, true)
            .expect_err("must refuse")
            .to_string();
        assert!(err.contains(REFUSAL_MISSING_CAMERA), "{err}");
    }

    #[test]
    fn iso_requires_screen_or_window() {
        let mut params = base_params();
        params.sources.screen_id = None;
        params.sources.window_id = None;
        let err = validate_separate_source_recordings_on(&params, true)
            .expect_err("must refuse")
            .to_string();
        assert!(err.contains(REFUSAL_MISSING_SCREEN), "{err}");
    }

    #[test]
    fn iso_refuses_to_drop_the_combined_master() {
        let mut params = base_params();
        params.output.separate_source_recordings = Some(SeparateSourceRecordingsSettings {
            enabled: true,
            keep_combined: false,
        });
        let err = validate_separate_source_recordings_on(&params, true)
            .expect_err("must refuse")
            .to_string();
        assert!(err.contains(REFUSAL_DROP_COMBINED), "{err}");
    }

    #[test]
    fn window_counts_as_screen_role() {
        let mut params = base_params();
        params.sources.screen_id = None;
        params.sources.window_id = Some("window:1".into());
        assert!(validate_separate_source_recordings_on(&params, true).is_ok());
    }

    #[test]
    fn iso_is_refused_up_front_where_the_platform_cannot_write_it() {
        // Release test 146, plan 0001: Linux and Windows showed the switch and
        // then refused Record after the take's rows existed.
        let params = base_params();
        assert!(validate_separate_source_recordings_on(&params, true).is_ok());
        let err = validate_separate_source_recordings_on(&params, false)
            .expect_err("must refuse")
            .to_string();
        assert!(err.contains(REFUSAL_UNSUPPORTED_PLATFORM), "{err}");
        let mut off = base_params();
        off.output.separate_source_recordings = Some(SeparateSourceRecordingsSettings {
            enabled: false,
            keep_combined: true,
        });
        assert!(validate_separate_source_recordings_on(&off, false).is_ok());
        assert_eq!(
            SEPARATE_SOURCE_RECORDINGS_SUPPORTED,
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
    }

    #[test]
    fn plan_keeps_combined_and_lists_both_iso_roles() {
        let plan = SourceIsoPlan::from_settings(&SeparateSourceRecordingsSettings {
            enabled: true,
            keep_combined: true,
        })
        .expect("plan");
        assert_eq!(
            plan.roles,
            vec![
                RecordingRole::Combined,
                RecordingRole::Screen,
                RecordingRole::Camera
            ]
        );
        assert_eq!(
            plan.iso_roles().collect::<Vec<_>>(),
            vec![RecordingRole::Screen, RecordingRole::Camera]
        );
        assert!(
            SourceIsoPlan::from_settings(&SeparateSourceRecordingsSettings::default()).is_none()
        );
    }

    #[tokio::test]
    async fn arm_waits_for_a_cold_cameras_first_frame_and_bounds_the_wait() {
        // Plan 200 D2: a camera not live at arm time reports its first frame
        // a few polls later; the leg takes that size, not the canvas.
        let mut probes = 0;
        let format = poll_camera_format(
            || {
                probes += 1;
                let ready = probes >= 3;
                async move { ready.then_some((1280, 960)) }
            },
            Duration::from_secs(2),
            Duration::from_millis(1),
        )
        .await;
        assert_eq!(format, Some((1280, 960)));
        assert_eq!(probes, 3);
        // A camera that never reports gives up at the bound (canvas size).
        let started = Instant::now();
        let never = poll_camera_format(
            || async { None },
            Duration::from_millis(60),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(never, None);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(60), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");
    }

    #[tokio::test]
    async fn arm_takes_a_live_cameras_format_without_restarting_it() {
        let state = test_state();
        let params = base_params();
        let camera = VideoSettings {
            width: 1280,
            height: 960,
            ..params.output.video.clone()
        };
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:1",
            &params.layout,
            &camera,
        )
        .await;
        assert_eq!(
            arm_camera_format(&state, &params, "ffmpeg").await,
            Some((1280, 960))
        );
        assert_eq!(
            camera_leg_size(Some((1280, 960)), (1920, 1080)),
            (1280, 960)
        );
    }

    #[test]
    fn camera_file_is_the_cameras_own_size_inside_the_canvas() {
        // Plan 200 D2: never an upscale, never larger than the canvas.
        assert_eq!(
            camera_leg_size(Some((1920, 1080)), (3840, 2160)),
            (1920, 1080),
            "1080p camera on a 4K canvas"
        );
        assert_eq!(
            camera_leg_size(Some((3840, 2160)), (1920, 1080)),
            (1920, 1080),
            "4K camera capped at a 1080p canvas"
        );
        assert_eq!(
            camera_leg_size(Some((1280, 960)), (1920, 1080)),
            (1280, 960),
            "a 4:3 camera keeps its aspect: no pillarbox"
        );
        assert_eq!(
            camera_leg_size(Some((4032, 3024)), (1920, 1080)),
            (1440, 1080),
            "a large 4:3 camera fits by height"
        );
        assert_eq!(
            camera_leg_size(Some((1080, 1920)), (1920, 1080)),
            (606, 1080),
            "a portrait camera fits by height, rounded down to even"
        );
        assert_eq!(
            camera_leg_size(Some((1279, 719)), (1920, 1080)),
            (1278, 718),
            "odd sizes round down to even, never up"
        );
        assert_eq!(
            camera_leg_size(Some((1080, 1920)), (1080, 1920)),
            (1080, 1920),
            "a vertical canvas"
        );
        // Unknown format at arm time: the canvas, as before plan 200.
        assert_eq!(camera_leg_size(None, (2560, 1440)), (2560, 1440));
        assert_eq!(camera_leg_size(Some((0, 0)), (2560, 1440)), (2560, 1440));
    }

    #[test]
    fn camera_file_bitrate_follows_its_pixels_with_a_floor() {
        // A 1080p camera on 4K30 at 30 Mbps: a quarter of the pixels.
        assert_eq!(
            camera_leg_bitrate_kbps(30_000, (1920, 1080), (3840, 2160), 30),
            7_500
        );
        // The canvas size keeps the canvas bitrate.
        assert_eq!(
            camera_leg_bitrate_kbps(8_000, (2560, 1440), (2560, 1440), 30),
            8_000
        );
        // A thin canvas bitrate meets the 4 Mbps floor at 1080p30.
        assert_eq!(
            camera_leg_bitrate_kbps(8_000, (1920, 1080), (3840, 2160), 30),
            4_000
        );
        // The floor scales with pixel rate: 1080p60 floors at 8 Mbps.
        assert_eq!(
            camera_leg_bitrate_kbps(12_000, (1920, 1080), (3840, 2160), 60),
            8_000
        );
        // Small cameras scale down with the canvas share.
        assert_eq!(
            camera_leg_bitrate_kbps(8_000, (640, 480), (2560, 1440), 30),
            666
        );
        // Never above the canvas bitrate, floor or not.
        assert_eq!(
            camera_leg_bitrate_kbps(3_000, (1920, 1080), (1920, 1080), 30),
            3_000
        );
    }

    #[test]
    fn a_stopped_early_file_exports_beside_combined() {
        let public = Path::new("/Movies/Videorc");
        let hidden = public.join(".videorc-iso-1b2c").join("take-screen.mkv");
        assert_eq!(
            public_mp4_output_path(&hidden),
            public.join("take-screen.mp4")
        );
        // A published separate file and an ordinary recording are unchanged.
        assert_eq!(
            public_mp4_output_path(&public.join("take-camera.mkv")),
            public.join("take-camera.mp4")
        );
        assert_eq!(
            public_mp4_output_path(&public.join(".videorc-iso-").join("take.mkv")),
            public.join(".videorc-iso-").join("take.mp4")
        );
    }

    #[test]
    fn the_private_capture_folder_is_removed_only_when_empty() {
        let root =
            std::env::temp_dir().join(format!("videorc-p200-iso-dir-{}", uuid::Uuid::new_v4()));
        let hidden = root.join(".videorc-iso-test");
        std::fs::create_dir_all(&hidden).unwrap();
        let file = hidden.join("take-screen.mkv");
        std::fs::write(&file, b"partial").unwrap();
        remove_empty_capture_directory(&file);
        assert!(file.exists(), "a folder that still holds the file stays");
        std::fs::remove_file(&file).unwrap();
        remove_empty_capture_directory(&file);
        assert!(!hidden.exists(), "the empty private folder goes");
        // Never any other folder, even an empty one.
        let public_file = root.join("take.mkv");
        remove_empty_capture_directory(&public_file);
        assert!(root.exists());
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn iso_paths_sit_beside_the_combined_file() {
        let combined = Path::new("/tmp/videorc-session-20261006-120000-abc.mkv");
        assert_eq!(
            recording_role_mkv_path(combined, RecordingRole::Combined),
            combined
        );
        assert_eq!(
            recording_role_mkv_path(combined, RecordingRole::Screen),
            Path::new("/tmp/videorc-session-20261006-120000-abc-screen.mkv")
        );
        assert_eq!(
            recording_role_mkv_path(combined, RecordingRole::Camera),
            Path::new("/tmp/videorc-session-20261006-120000-abc-camera.mkv")
        );
    }

    #[test]
    fn settings_round_trip_default_omitted() {
        let settings = SeparateSourceRecordingsSettings::default();
        assert!(!settings.enabled);
        assert!(settings.keep_combined);
        let json = serde_json::to_string(&settings).unwrap();
        let back: SeparateSourceRecordingsSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
        let output: OutputSettings = serde_json::from_str(
            r#"{"recordEnabled":true,"streamEnabled":false,"keepOriginalMkv":false,
                "video":{"preset":"tutorial-1080p30","width":1920,"height":1080,"fps":30,"bitrateKbps":8000},
                "rtmp":{"preset":"custom","serverUrl":"","streamKey":""},
                "separateSourceRecordings":{"enabled":true}}"#,
        )
        .unwrap();
        let settings = separate_settings(&output);
        assert!(
            settings.enabled && settings.keep_combined,
            "keepCombined defaults true"
        );
    }

    #[test]
    fn iso_muxer_args_copy_video_and_carry_one_pcm_track() {
        let args = iso_muxer_ffmpeg_args(
            Path::new("/tmp/v.h264"),
            Some(Path::new("/tmp/a.f32le")),
            EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            60,
            RecordingRole::Camera,
            Path::new("/tmp/out-camera.mkv"),
            0,
        )
        .unwrap();
        let joined = args.join(" ");
        assert!(
            joined.contains("-f f32le -ar 48000 -ac 2 -i /tmp/a.f32le"),
            "{joined}"
        );
        assert!(
            joined.contains("-use_wallclock_as_timestamps 1 -f h264 -framerate 60 -i /tmp/v.h264"),
            "{joined}"
        );
        assert!(joined.contains("-map 1:v:0 -c:v copy"), "{joined}");
        assert!(
            joined.contains(
                "-map 0:a? -metadata:s:a:0 title=Microphone -metadata:s:a:0 handler_name=Microphone -c:a pcm_s16le"
            ),
            "{joined}"
        );
        assert!(
            joined.ends_with("-shortest -f matroska -r:v 60 -flush_packets 1 -cluster_time_limit 500 /tmp/out-camera.mkv"),
            "{joined}"
        );
        assert!(
            joined.contains("-af apad,asetnsamples=n=480:p=0"),
            "video EOF owns the silent audio tail"
        );
    }

    #[test]
    fn iso_muxer_args_without_audio_have_no_audio_map() {
        let args = iso_muxer_ffmpeg_args(
            Path::new("/tmp/v.h264"),
            None,
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
            30,
            RecordingRole::Screen,
            Path::new("/tmp/out-screen.mkv"),
            0,
        )
        .unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("-f mpegts -i /tmp/v.h264"), "{joined}");
        assert!(joined.contains("-map 0:v:0 -c:v copy"), "{joined}");
        assert!(!joined.contains("-c:a"), "{joined}");
    }

    #[test]
    fn iso_muxer_args_refuse_raw_yuv() {
        let error = iso_muxer_ffmpeg_args(
            Path::new("/tmp/v.yuv"),
            None,
            EncoderBridgeVideoOutput::RawYuv420p,
            30,
            RecordingRole::Screen,
            Path::new("/tmp/out.mkv"),
            0,
        )
        .expect_err("raw YUV cannot be stream-copied");
        assert!(
            format!("{error:#}").contains("encoded VideoToolbox or Media Foundation"),
            "{error:#}"
        );
    }
}

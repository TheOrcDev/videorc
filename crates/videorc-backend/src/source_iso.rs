//! Separate source recordings (Plan 157): optional Screen + Camera ISO takes
//! from one capture session, with a file per running camera (plan 279 M7).
//!
//! One capture graph, extra writers. The compositor renders more legs
//! (Screen alone, each camera alone) into their own frame stores; each leg gets its
//! own VideoToolbox encoder bridge and its own FFmpeg muxer. The session audio
//! bus offers every written chunk's ingredients to two PCM taps: the processed
//! microphone (→ each Camera file) and the gained system contribution (→ Screen
//! file). The Combined master, preview and every stream leg are untouched.
//! On Linux each file has an FFmpeg encoder instead (`source_iso_linux.rs`).
//!
//! Pure contract helpers (validation, naming, FFmpeg args) live at the top so
//! they can be unit tested; the runtime that owns the writers follows.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::compositor::source_iso_batch::MAX_CAMERA_FILES;
use crate::compositor::{
    CompositorSourceIsoFrameStores, CompositorSourceIsoTake, SourceIsoCameraLeg,
};
use crate::encoder_bridge::{
    EncoderBridgeOutputRole, EncoderBridgeRecordingSession, EncoderBridgeVideoOutput,
    begin_encoder_bridge_shutdown, start_synthetic_recording_bridge,
};
use crate::protocol::{
    OutputSettings, SeparateSourceRecordingsSettings, SourceSelection, StartSessionParams,
    VideoSettings,
};
use crate::source_audio_tap::{SourceAudioTap, SourceAudioTaps};
#[cfg(target_os = "linux")]
use crate::source_iso_linux::{LinuxFileWriter, LinuxFiles, MainRecording};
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
const ELIGIBLE_SOURCES: &str =
    "Separate source recordings need a camera and a screen or window, or two cameras.";
/// Where Separate source recordings can run: the ISO legs need a timestamped
/// encoded MPEG-TS bridge, VideoToolbox on macOS and Media Foundation on
/// Windows (#1631), or a Linux encoder per file (plan 279 M12).
pub const SEPARATE_SOURCE_RECORDINGS_SUPPORTED: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));
/// Health code when a session asked for ISO legs but the capture path cannot
/// carry them (legacy FFmpeg capture, raw YUV bridge, Windows D3D11 pump).
pub const HEALTH_UNAVAILABLE: &str = "separate-source-recordings-unavailable";
pub const HEALTH_STARTED: &str = "separate-source-recordings-started";
pub const HEALTH_FINISHED: &str = "separate-source-recordings-finished";
pub const HEALTH_ROLE_FAILED: &str = "separate-source-recordings-role-failed";
/// Plan 200 D1: a separate file stopped so Combined keeps up. One event per
/// file; it keeps what it recorded.
pub const HEALTH_SHED: &str = "separate-source-recordings-shed";
/// Plan 279 M7: the computer runs no further encoder, so a further camera has
/// no file of its own in this take.
pub const HEALTH_ENCODER_LIMIT: &str = "separate-source-recordings-encoder-limit";
/// W427: one or more separate files finished after Stop without real sound
/// they owed (forced tap drain past deadline). One event per take.
pub const HEALTH_SOUND_INCOMPLETE: &str = "separate-source-recordings-sound-incomplete";
/// 0.5 s in 48 kHz frames, matching [`UNSEEN_SHORTFALL`].
const UNSEEN_SHORTFALL_FRAMES: u64 = 24_000;

/// One separate file whose real sound did not arrive in time at Stop (W427).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeparateFileSoundReport {
    pub file_name: String,
    pub shortfall: crate::source_audio_tap::SoundShortfall,
}

/// What [`SourceIsoRuntime::finish`] returns once every role supervisor ends.
#[derive(Debug, Default)]
pub struct SourceIsoFinishReport {
    pub roles: Vec<FinishedSourceIsoRole>,
    pub sound_shortfalls: Vec<SeparateFileSoundReport>,
}

fn join_file_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// W427: one plain-English notice per take when one or more separate files
/// could not get their remaining real sound in time at Stop. Format is
/// `"{title}. {detail}"` so Health shows one readable sentence block and the
/// app splits title and detail cleanly.
pub fn separate_files_sound_incomplete_message(
    reports: &[SeparateFileSoundReport],
    main_recording_complete: bool,
) -> Option<String> {
    use crate::source_audio_tap::SoundShortfall;
    if reports.is_empty() {
        return None;
    }
    let complete = if main_recording_complete {
        " The main recording is complete."
    } else {
        ""
    };
    let (title, body) = match reports {
        [only] => match only.shortfall {
            SoundShortfall::NoSound => (
                format!("{} file has no sound", only.file_name),
                "Its sound wasn't ready in time when you stopped.",
            ),
            SoundShortfall::MissingEnd => (
                format!("{} file is missing sound at the end", only.file_name),
                "The last part of its sound wasn't ready in time when you stopped.",
            ),
        },
        many => {
            let names: Vec<&str> = many
                .iter()
                .map(|report| report.file_name.as_str())
                .collect();
            let joined = join_file_names(&names);
            let all_no_sound = many
                .iter()
                .all(|report| report.shortfall == SoundShortfall::NoSound);
            let all_missing_end = many
                .iter()
                .all(|report| report.shortfall == SoundShortfall::MissingEnd);
            if all_no_sound {
                (
                    format!("{joined} files have no sound"),
                    "Their sound wasn't ready in time when you stopped.",
                )
            } else if all_missing_end {
                (
                    format!("{joined} files are missing sound at the end"),
                    "The last part of their sound wasn't ready in time when you stopped.",
                )
            } else {
                (
                    format!("{joined} files are missing sound"),
                    "Their sound wasn't ready in time when you stopped.",
                )
            }
        }
    };
    Some(format!("{title}. {body}{complete}"))
}

/// The notice's words, shown as they are by both apps (owner-approved, W135):
/// the file named with its own real end, and the main recording mentioned only
/// while it is still running.
fn shed_message(file: &str, frames: u64, fps: u32, main_is_recording: bool) -> String {
    let end = timecode(frames * 1_000 / u64::from(fps.max(1)));
    let main = if main_is_recording {
        " Your main recording keeps going."
    } else {
        ""
    };
    format!("Your computer couldn't keep up. The {file} file ends at {end}.{main}")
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
    /// At most [`UNSEEN_SHORTFALL`] short of Stop. Nobody sees that, so it is
    /// saved and logged, and neither a notice nor the Library mentions it.
    JustBeforeStop,
}

/// A file at most this much short of Stop raises no notice (decided 2026-12-25):
/// a warning about one missing picture would only worry people.
const UNSEEN_SHORTFALL: Duration = Duration::from_millis(500);

impl SourceIsoEarlyEnd {
    /// `sourceIsoOutcome` in the row's diagnostics and the session log code.
    pub const fn outcome(self) -> &'static str {
        match self {
            Self::SourceRemoved => "source-removed",
            Self::Shed => "shed",
            Self::JustBeforeStop => "just-before-stop",
        }
    }

    fn reason(self, subject: &str) -> String {
        match self {
            Self::SourceRemoved => {
                format!("{subject} recording ended because its selected source was removed.")
            }
            Self::Shed => {
                format!("{subject} recording stopped to keep the main recording smooth.")
            }
            Self::JustBeforeStop => {
                format!("{subject} recording ended at its last picture, just before Stop.")
            }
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
    role: &'static str,
    phase: &'static str,
    at_ms: f64,
}

#[cfg(test)]
static SOURCE_ISO_TEARDOWN_TRACE: std::sync::Mutex<Vec<SourceIsoTeardownTiming>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn test_trace_teardown(session_id: &str, file: SourceIsoFile, phase: &'static str) {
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
            role: file.slug(),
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

/// One file of a take: its role and, for a camera, its place among the take's
/// cameras. The first camera's file keeps the names a take of one camera has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SourceIsoFile {
    pub role: RecordingRole,
    pub camera: usize,
}

impl From<RecordingRole> for SourceIsoFile {
    fn from(role: RecordingRole) -> Self {
        Self { role, camera: 0 }
    }
}

impl SourceIsoFile {
    pub const fn camera(place: usize) -> Self {
        Self {
            role: RecordingRole::Camera,
            camera: place,
        }
    }

    /// Ends the file's name and its Library row's id.
    pub const fn slug(self) -> &'static str {
        match (self.role, self.camera) {
            (RecordingRole::Camera, 1) => "camera-2",
            (RecordingRole::Camera, 2) => "camera-3",
            (RecordingRole::Camera, 3) => "camera-4",
            (role, _) => role.as_str(),
        }
    }

    /// The Library row of this file of `take_id`.
    pub fn session_id(self, take_id: &str) -> String {
        format!("{take_id}-{}", self.slug())
    }

    /// The take a separate file's row belongs to; `None` for any other row.
    pub fn take_of(session_id: &str) -> Option<&str> {
        std::iter::once(RecordingRole::Screen.into())
            .chain((0..MAX_CAMERA_FILES).map(Self::camera))
            .find_map(|file: Self| session_id.strip_suffix(file.slug())?.strip_suffix('-'))
            .filter(|take_id| !take_id.is_empty())
    }
}

/// A camera whose own file a take records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedCamera {
    pub id: String,
    pub name: Option<String>,
    /// Its frame's size, when it delivers already.
    pub format: Option<(u32, u32)>,
}

/// One separate file's Library row, reserved before the take starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIsoReservation {
    pub file: SourceIsoFile,
    /// The camera's name; see [`SourceIsoPlan::label`].
    pub label: Option<String>,
    pub path: PathBuf,
}

/// The files beside Combined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIsoPlan {
    pub screen: bool,
    /// The selected camera, then the scene's others, then the ready ones.
    pub cameras: Vec<PlannedCamera>,
}

impl SourceIsoPlan {
    pub fn files(&self) -> impl Iterator<Item = SourceIsoFile> + '_ {
        self.screen
            .then(|| RecordingRole::Screen.into())
            .into_iter()
            .chain((0..self.cameras.len()).map(SourceIsoFile::camera))
    }

    /// The camera's name, in a take with more than one camera file.
    pub fn label(&self, file: SourceIsoFile) -> Option<String> {
        if file.role != RecordingRole::Camera || self.cameras.len() < 2 {
            return None;
        }
        let (before, rest) = self.cameras.split_at_checked(file.camera)?;
        let Some(name) = rest.first()?.name.as_ref() else {
            return Some(format!("Camera {}", file.camera + 1));
        };
        // Two cameras of one model have one name.
        let same = before
            .iter()
            .filter(|other| other.name.as_ref() == Some(name));
        Some(match same.count() {
            0 => name.clone(),
            earlier => format!("{name} {}", earlier + 1),
        })
    }

    /// The Library rows to reserve before a muxer can write.
    pub fn reservations(&self, combined_mkv_path: &Path) -> Vec<SourceIsoReservation> {
        self.files()
            .map(|file| SourceIsoReservation {
                file,
                label: self.label(file),
                path: recording_role_mkv_path(combined_mkv_path, file),
            })
            .collect()
    }

    #[cfg(test)]
    pub fn of_cameras(screen: bool, names: &[&str]) -> Self {
        let camera = |name: &&str| PlannedCamera {
            id: format!("camera:{name}"),
            name: Some(name.to_string()),
            format: None,
        };
        Self {
            screen,
            cameras: names.iter().map(camera).collect(),
        }
    }

    /// How a notice names the file: "Screen", "Camera", or the camera's name.
    fn file_name(&self, file: SourceIsoFile) -> String {
        self.label(file)
            .unwrap_or_else(|| file.role.title_suffix().to_string())
    }

    /// How reasons and logs name the file. The apps read its role from the
    /// first word and the camera from the brackets.
    fn subject(&self, file: SourceIsoFile) -> String {
        let role = file.role.title_suffix();
        match self.label(file) {
            Some(label) => format!("{role} ({label})"),
            None => role.to_string(),
        }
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
            "{REFUSAL_UNSUPPORTED_PLATFORM}: This computer can't save separate files. Turn them off in Output to record."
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
    if !names_source(&params.sources.camera_id) {
        bail!("{REFUSAL_MISSING_CAMERA}: {ELIGIBLE_SOURCES}");
    }
    Ok(())
}

fn names_source(id: &Option<String>) -> bool {
    id.as_deref().is_some_and(|id| !id.trim().is_empty())
}

/// The take has a Screen file.
pub(crate) fn names_screen(sources: &crate::protocol::SourceSelection) -> bool {
    names_source(&sources.screen_id) || names_source(&sources.window_id)
}

pub fn separate_settings(output: &OutputSettings) -> SeparateSourceRecordingsSettings {
    output.separate_source_recordings.unwrap_or_default()
}

pub fn is_armed(output: &OutputSettings) -> bool {
    separate_settings(output).enabled
}

/// The files of the take `params` starts. A camera other than the selected one
/// has a file when it delivers now: one that doesn't is on no output, and
/// would only hold up the start.
///
/// Two cameras need no screen; one camera without a screen is what Combined
/// records already, and is refused.
pub async fn armed_plan(
    state: &AppState,
    params: &StartSessionParams,
) -> Result<Option<SourceIsoPlan>> {
    if !is_armed(&params.output) {
        return Ok(None);
    }
    let mut cameras: Vec<PlannedCamera> = Vec::new();
    if let Some(selected) = params.sources.camera_id.as_ref() {
        cameras.push(PlannedCamera {
            id: selected.clone(),
            name: state.cameras.name_of(selected),
            format: None,
        });
    }
    let ready = state.cameras.ready_ids();
    for camera_id in params.sources.cameras.iter().chain(&ready) {
        if cameras.len() == MAX_CAMERA_FILES {
            break;
        }
        let known = cameras
            .iter()
            .any(|camera| state.cameras.same_camera(&camera.id, camera_id));
        if known {
            continue;
        }
        if let Some((id, format)) = state.cameras.delivering(camera_id).await {
            cameras.push(PlannedCamera {
                name: state.cameras.name_of(&id),
                id,
                format: Some(format),
            });
        }
    }
    let screen = names_screen(&params.sources);
    if !screen && cameras.len() < 2 {
        bail!("{REFUSAL_MISSING_SCREEN}: {ELIGIBLE_SOURCES}");
    }
    Ok(Some(SourceIsoPlan { screen, cameras }))
}

/// What the compositor draws for the plan's files. `selected_format` is the
/// selected camera's size (see [`arm_camera_format`]).
pub fn compositor_take(
    plan: &SourceIsoPlan,
    output: crate::compositor::CompositorSourceIsoOutput,
    selected_format: Option<(u32, u32)>,
) -> CompositorSourceIsoTake {
    let canvas = (output.width, output.height);
    CompositorSourceIsoTake {
        output,
        screen: plan.screen,
        cameras: plan
            .cameras
            .iter()
            .enumerate()
            .map(|(place, camera)| SourceIsoCameraLeg {
                camera_id: camera.id.clone(),
                size: camera_leg_size(
                    if place == 0 {
                        selected_format
                    } else {
                        camera.format
                    },
                    canvas,
                ),
            })
            .collect(),
    }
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
        || crate::preview_camera::reopen_preview_camera_and_wait(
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

/// MKV path for one ISO file beside the Combined file. Combined keeps the
/// legacy name (every startup/ownership check keys on it); the ISO files
/// insert the role before the extension so a take's files sort together.
pub fn recording_role_mkv_path(
    combined_mkv_path: &Path,
    file: impl Into<SourceIsoFile>,
) -> PathBuf {
    let file = file.into();
    if file.role == RecordingRole::Combined {
        return combined_mkv_path.to_path_buf();
    }
    let stem = combined_mkv_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("videorc-session");
    combined_mkv_path.with_file_name(format!("{stem}-{}.mkv", file.slug()))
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

fn iso_video_fifo_path(session_id: &str, file: SourceIsoFile) -> PathBuf {
    crate::fifo::transport_path(&format!(
        "videorc-iso-{}-encoder-bridge-{session_id}.h264",
        file.slug()
    ))
}

fn iso_audio_fifo_path(session_id: &str, file: SourceIsoFile) -> PathBuf {
    crate::fifo::transport_path(&format!(
        "videorc-iso-{}-audio-{session_id}.f32le",
        file.slug()
    ))
}

/// FFmpeg argv for one ISO muxer: PCM tap first (so FFmpeg opens it before
/// draining video, as the Combined muxer does), then the encoded bridge FIFO,
/// stream copy + PCM, `-shortest` so video EOF ends the file.
#[cfg_attr(target_os = "linux", allow(dead_code))]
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
    append_iso_audio_output_args(&mut args, audio_input_index, role, track_shift_ms);
    args.extend([
        "-shortest".to_string(),
        "-f".to_string(),
        "matroska".to_string(),
        crate::ffmpeg::ffmpeg_file_path(output_mkv),
    ]);
    configure_iso_local_muxer(&mut args, output_mkv, fps)?;
    Ok(args)
}

/// A file's sound: its shift, its track's name, PCM.
pub(crate) fn append_iso_audio_output_args(
    args: &mut Vec<String>,
    audio_input_index: Option<usize>,
    role: RecordingRole,
    track_shift_ms: i32,
) {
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

/// One ISO file's writers.
pub struct SourceIsoWriter {
    pub file: SourceIsoFile,
    /// See `SourceIsoPlan::subject`.
    subject: String,
    /// See `SourceIsoPlan::file_name`.
    name: String,
    /// The camera a further camera's file keeps; the first file follows the
    /// selection.
    own_camera: Option<String>,
    pub mkv_path: PathBuf,
    intended_mkv_path: PathBuf,
    video_fifo: PathBuf,
    video_fifo_owned: bool,
    audio_fifo: Option<PathBuf>,
    bridge: Option<EncoderBridgeRecordingSession>,
    /// What feeds the file on Linux, in place of a bridge.
    #[cfg(target_os = "linux")]
    linux: Option<LinuxFileWriter>,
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
            .field("file", &self.file)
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
    supervisors: Vec<(
        SourceIsoFile,
        String,
        tokio::task::JoinHandle<Option<SeparateFileSoundReport>>,
    )>,
    /// Files that could not start, with their subject and why: the take goes without them.
    #[cfg(target_os = "linux")]
    left_out: Vec<(SourceIsoFile, String, String)>,
    #[cfg(test)]
    abort_done: Option<tokio::sync::oneshot::Sender<bool>>,
    #[cfg(test)]
    owned_pids: Vec<u32>,
}

/// What the stop path learned about one role's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedSourceIsoRole {
    pub file: SourceIsoFile,
    /// How reasons name the file.
    pub subject: String,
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
    /// W427: real unmuted sound missing because the tap had to be forced
    /// closed at Stop.
    pub sound_shortfall: Option<SeparateFileSoundReport>,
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
    #[cfg(target_os = "linux")]
    pub(crate) linux_encoder: &'a crate::recording::ResolvedFfmpegH264Encoder,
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
    for file in plan.files() {
        let path = iso_audio_fifo_path(session_id, file);
        if let Err(error) = crate::fifo::create_audio_new(&path) {
            taps.abort_all();
            for prior in taps.iter() {
                let _ = crate::fifo::cleanup(prior.path());
            }
            return Err(error.into());
        }
        let tap = SourceAudioTap::spawn(path, file.slug());
        match file.role {
            RecordingRole::Camera => taps.microphones.push(tap),
            RecordingRole::Screen => taps.system = Some(tap),
            RecordingRole::Combined => {}
        }
    }
    Ok(taps)
}

/// The PCM FIFO a file's muxer reads: its own microphone tap for a Camera file,
/// the system tap for the Screen file. The Combined muxer reads the bus FIFO,
/// never a tap.
pub(crate) fn role_audio_fifo(
    taps: &SourceAudioTaps,
    file: impl Into<SourceIsoFile>,
) -> Option<PathBuf> {
    role_audio_tap(taps, file.into()).map(|tap| tap.path().to_path_buf())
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
        #[cfg(target_os = "linux")]
        linux_encoder,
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
            #[cfg(target_os = "linux")]
            left_out: Vec::new(),
            #[cfg(test)]
            abort_done: None,
            #[cfg(test)]
            owned_pids: Vec::new(),
        },
        state,
    );
    let runtime = guard.runtime.as_mut().expect("armed guard");
    let writers = &mut runtime.writers;
    #[cfg(target_os = "linux")]
    let linux_files = LinuxFiles::new(
        plan.files(),
        video.fps,
        video_epoch.clone(),
        frame_stores.batches.clone(),
    );
    #[cfg(target_os = "linux")]
    if let Some(line) = crate::source_iso_linux::software_encoder_log(linux_encoder) {
        state.emit_log("info", line);
    }
    let mut start = |files: &[SourceIsoFile]| -> Result<()> {
        for &file in files {
            let mkv_path = recording_role_mkv_path(combined_mkv_path, file);
            if mkv_path.exists() {
                bail!(
                    "Refusing to start the {} recording because {} already exists",
                    file.slug(),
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
                .set_source_iso_capture_path(&file.session_id(session_id), &mkv_path)
            {
                let _ = std::fs::remove_dir(&directory);
                return Err(error);
            }
            let video_fifo = iso_video_fifo_path(session_id, file);
            writers.push(SourceIsoWriter {
                file,
                subject: plan.subject(file),
                name: plan.file_name(file),
                own_camera: (file.camera > 0).then(|| plan.cameras[file.camera].id.clone()),
                mkv_path: mkv_path.clone(),
                intended_mkv_path,
                video_fifo: video_fifo.clone(),
                video_fifo_owned: false,
                audio_fifo: role_audio_fifo(&taps, file),
                bridge: None,
                #[cfg(target_os = "linux")]
                linux: None,
                child: None,
                pid: 0,
                stderr_task: None,
                #[cfg(all(test, unix))]
                reader_resume_task: None,
            });
            crate::fifo::create_new(&video_fifo)
                .with_context(|| format!("Could not create the {} video FIFO", file.slug()))?;
            writers
                .last_mut()
                .expect("registered writer")
                .video_fifo_owned = true;
            let audio_fifo = role_audio_fifo(&taps, file);
            #[cfg(target_os = "linux")]
            let args = {
                let (store, video) =
                    file_store_and_video(file, &frame_stores, video, bitrate_kbps)?;
                writers.last_mut().expect("registered writer").linux =
                    Some(LinuxFileWriter::start(
                        linux_files.clone(),
                        file,
                        store,
                        (video.width, video.height),
                        video_fifo.clone(),
                    )?);
                crate::source_iso_linux::file_ffmpeg_args(
                    &video_fifo,
                    audio_fifo.as_deref(),
                    &video,
                    file.role,
                    &mkv_path,
                    track_shift_ms,
                    linux_encoder,
                )?
            };
            #[cfg(not(target_os = "linux"))]
            let args = iso_muxer_ffmpeg_args(
                &video_fifo,
                audio_fifo.as_deref(),
                video_output,
                video.fps,
                file.role,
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
            // Combined's encoder and the compositor come first on a busy CPU.
            #[cfg(target_os = "linux")]
            unsafe {
                command.pre_exec(|| {
                    libc::nice(5);
                    Ok(())
                });
            }
            let mut child = crate::process_job::spawn_owned_tokio(&mut command)
                .with_context(|| format!("Could not start the {} muxer", file.slug()))?;
            let pid = child.id().unwrap_or_default();
            let stderr_task = child.stderr.take().map(|stderr| {
                let state = state.clone();
                let label = file.slug();
                #[cfg(target_os = "linux")]
                let read_log = writers
                    .last()
                    .and_then(|writer| writer.linux.as_ref())
                    .map(LinuxFileWriter::log_reader);
                tokio::spawn(async move {
                    use tokio::io::AsyncBufReadExt;
                    let mut lines = tokio::io::BufReader::new(stderr).lines();
                    let mut emitted = 0;
                    while let Ok(Some(line)) = lines.next_line().await {
                        #[cfg(target_os = "linux")]
                        if let Some(read_log) = read_log.as_ref() {
                            read_log(&line);
                        }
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
            if file == SourceIsoFile::camera(0)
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
        // Linux has none: its files follow Combined.
        for writer in writers.iter_mut().filter(|writer| !writer.follows_main()) {
            let (store, role_video) =
                file_store_and_video(writer.file, &frame_stores, video, bitrate_kbps)?;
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
                format!("Could not start the {} encoder bridge", writer.file.slug())
            })?;
            writer.bridge = Some(bridge);
        }
        Ok(())
    };
    #[cfg(not(target_os = "linux"))]
    let result = start(&plan.files().collect::<Vec<_>>());
    // No separate file stops the main recording, also not at the start.
    #[cfg(target_os = "linux")]
    let result: Result<()> = {
        for file in plan.files() {
            if let Err(error) = start(&[file]) {
                linux_files.leave_out(file);
                let left = (file, plan.subject(file), format!("{error:#}"));
                runtime.left_out.push(left);
            }
        }
        Ok(())
    };
    match result {
        Ok(()) => {
            #[cfg(target_os = "linux")]
            let left_out = |file| runtime.left_out.iter().any(|(left, ..)| *left == file);
            #[cfg(not(target_os = "linux"))]
            let left_out = |_: SourceIsoFile| false;
            let files = writers
                .iter()
                .filter(|writer| !left_out(writer.file))
                .map(|writer| match writer.file.role {
                    RecordingRole::Camera => {
                        let (width, height) = frame_stores.cameras[writer.file.camera].leg.size;
                        format!("{} {width}x{height}", writer.file.slug())
                    }
                    _ => writer.file.slug().to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            state.emit_log(
                "info",
                format!("Separate source recordings armed for session {session_id}: {files}."),
            );
            Ok(guard)
        }
        Err(error) => Err(error),
    }
}

/// The compositor leg a file records, with its size and bitrate. Plan 200 D2: a
/// Camera file is the camera's own size (the leg the compositor draws, fixed at
/// arm time), at a bitrate scaled by its pixels. The Screen file stays on the
/// canvas.
fn file_store_and_video(
    file: SourceIsoFile,
    frame_stores: &CompositorSourceIsoFrameStores,
    video: &VideoSettings,
    bitrate_kbps: u32,
) -> Result<(crate::compositor::CompositorFrameStore, VideoSettings)> {
    Ok(match file.role {
        RecordingRole::Screen => (
            frame_stores.screen.clone(),
            VideoSettings {
                bitrate_kbps,
                ..video.clone()
            },
        ),
        RecordingRole::Camera => {
            let camera = frame_stores
                .cameras
                .get(file.camera)
                .context("The compositor draws no picture for this camera's file")?;
            let (width, height) = camera.leg.size;
            (
                camera.store.clone(),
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
                },
            )
        }
        RecordingRole::Combined => unreachable!("the plan's files never name Combined"),
    })
}

impl SourceIsoRuntime {
    /// Signals every ISO bridge to stop (closing its video FIFO at writer
    /// exit, which ends the muxer through `-shortest`). Non-blocking; the
    /// monitor finishes the teardown.
    pub fn request_stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        for writer in &self.writers {
            #[cfg(target_os = "linux")]
            if let Some(linux) = writer.linux.as_ref() {
                linux.stop();
            }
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
                    file = writer.file.slug(),
                    failure = %failure,
                    "separate source writer failed before the take committed"
                );
            }
            if let Some(child) = writer.child.as_mut() {
                let _ = child.start_kill();
            }
            #[cfg(target_os = "linux")]
            if let Some(linux) = writer.linux.as_ref() {
                linux.stop();
            }
            if let Some(bridge) = writer.bridge.as_ref() {
                bridge.stop();
            }
            if let Some(task) = writer.stderr_task.take() {
                task.abort();
            }
        }
        for tap in self.taps.iter() {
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
    pub async fn finish(mut self, state: &AppState) -> SourceIsoFinishReport {
        self.request_stop();
        let mut sound_shortfalls = Vec::new();
        for (file, subject, task) in self.supervisors.drain(..) {
            match task.await {
                Ok(Some(report)) => sound_shortfalls.push(report),
                Ok(None) => {}
                Err(error) => {
                    let message = format!("{subject} recording supervisor failed: {error}");
                    let id = file.session_id(&self.session_id);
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
        }
        self.cleanup_fifos();
        crate::live_layout::reconcile_source_iso_capture_demand(state).await;
        // Role supervisors persist and register exports before completing.
        SourceIsoFinishReport {
            roles: Vec::new(),
            sound_shortfalls,
        }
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
                writer.file,
                writer.subject.clone(),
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
                    // Its encoder never opened: no file, and its row is gone.
                    let role = role?;
                    let sound_shortfall = if role.outcome.is_ok() {
                        role.sound_shortfall.clone()
                    } else {
                        None
                    };
                    #[cfg(test)]
                    test_trace_teardown(&session_id, role.file, "capture-reconciled");
                    #[cfg(test)]
                    let traced_role = role.file;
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
                    sound_shortfall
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

/// FFmpeg's own verdict on a separate file, whatever its sound tap saw.
fn muxer_exit_failure(subject: &str, status: std::process::ExitStatus) -> Option<String> {
    (!status.success()).then(|| format!("{subject} muxer exited with {status}"))
}

fn role_audio_tap(taps: &SourceAudioTaps, file: SourceIsoFile) -> Option<&SourceAudioTap> {
    match file.role {
        RecordingRole::Camera => taps.microphones.get(file.camera),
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

/// Sound the muxer must have read to reach `elapsed` in its file: a positive
/// shift opens the track with silence of its own, a negative one trims its start.
fn source_iso_file_sound_frames(elapsed: Duration, track_shift_ms: i32) -> u64 {
    let shift = i128::from(track_shift_ms) * 1_000_000;
    let nanos = u128::try_from(elapsed.as_nanos() as i128 - shift).unwrap_or(0);
    (nanos * 48_000).div_ceil(1_000_000_000) as u64
}

/// How much a separate file holds when its encoder kept only `kept` frames and
/// they end before the file's own end. `None` for a file that reached its end,
/// and for one without a picture, which is empty and says so itself.
fn source_iso_short_end(
    kept: Option<u64>,
    fps: u32,
    epoch: Instant,
    ended_at: Instant,
) -> Option<(u64, Duration)> {
    let frames = kept.filter(|frames| *frames > 0)?;
    let end = crate::compositor::source_iso_batch::source_iso_frame_boundary(epoch, fps, frames);
    (end < ended_at).then(|| (frames, end.saturating_duration_since(epoch)))
}

/// Waits for the bus to bring the file's sound up to its end. Also over when
/// the bus has ended: [`SourceAudioTap::missing_at_end`] then says what never
/// came. The bus has a limit of its own after Stop and says so when it ends,
/// so only one that is silent for longer than that limit is stuck.
pub(crate) async fn wait_for_source_iso_audio_boundary(
    tap: &SourceAudioTap,
    required_frames: u64,
    needed_frames: impl Fn() -> u64,
) -> std::result::Result<(), String> {
    tap.end_at_frame(required_frames);
    tap.file_needs_frames(needed_frames());
    let mut readiness = tokio::time::interval(Duration::from_millis(5));
    let mut heard = (tap.offered_frames(), tokio::time::Instant::now());
    loop {
        // The end first: whatever the bus offered before it is counted below.
        let ended = tap.sound_ended();
        let offered = tap.offered_frames();
        if offered >= required_frames {
            return Ok(());
        }
        if tap.failure_after_end().is_some() {
            // The file may have ended short since the last look.
            tap.file_needs_frames(needed_frames());
            if let Some(error) = tap.failure_after_end() {
                return Err(error);
            }
        }
        if ended {
            return Ok(());
        }
        if offered > heard.0 {
            heard = (offered, tokio::time::Instant::now());
        } else if heard.1.elapsed() >= SILENT_BUS_LIMIT {
            return Err(SOUND_NEVER_CAME.into());
        }
        readiness.tick().await;
    }
}

/// On Linux the bus may wait this long for a main FFmpeg that reads nothing,
/// and still bring all of the sound afterwards.
#[cfg(target_os = "linux")]
pub(crate) const SILENT_BUS_LIMIT: Duration =
    crate::session_audio::STOP_BACKLOG_DRAIN_MAX.saturating_add(Duration::from_secs(5));
#[cfg(not(target_os = "linux"))]
pub(crate) const SILENT_BUS_LIMIT: Duration = Duration::from_secs(2);
const SOUND_NEVER_CAME: &str = "Audio bus ended before the role's required stop samples arrived";
/// The longest part of its sound, up to its own end, a file may lack because
/// the bus ended early. It counts bus samples, so a sync offset is in it.
const UNREACHED_SOUND_LIMIT: u64 = 2 * 48_000;
/// How long a file that has all its sound waits for the bus to end after Stop:
/// longer than the bus itself may go on, also with a sound offset of 1 s. Linux
/// throws no sound away, so there a long wait would only cost time.
pub(crate) const BUS_END_WAIT: Duration = if cfg!(target_os = "linux") {
    Duration::from_millis(700)
} else {
    Duration::from_secs(2)
};

/// A file can have its sound before the bus ends, and only as it ends does the
/// bus say what it lost. During the take the bus goes on, and nothing counts as
/// lost yet.
pub(crate) async fn wait_for_bus_end_after_stop(
    tap: &SourceAudioTap,
    stop: &std::sync::atomic::AtomicBool,
) {
    if !stop.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let bus_ends = async {
        while !tap.sound_ended() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let _ = tokio::time::timeout(BUS_END_WAIT, bus_ends).await;
}

/// Watches for the streamer taking a camera off the ready list, which ends its
/// file and lets the camera go. A scene switch that leaves the camera out, or
/// an unplugged one, does not: its file goes on beside Combined.
#[derive(Debug, Default)]
struct OnReadyList {
    seen: bool,
}

impl OnReadyList {
    async fn left(&mut self, state: &AppState, camera_id: &str) -> bool {
        if state.cameras.is_ready(camera_id) {
            self.seen = true;
        }
        if !self.seen || state.cameras.is_ready(camera_id) {
            return false;
        }
        let in_use = crate::compositor::cameras_in_use(state).await;
        !in_use
            .on_air
            .iter()
            .any(|shown| state.cameras.same_camera(shown, camera_id))
    }
}

/// The source a file records now.
async fn recorded_source(
    state: &AppState,
    session_id: &str,
    writer: &SourceIsoWriter,
) -> Option<crate::source_registry::SourceKey> {
    use crate::source_registry::SourceKey;
    if writer.file.role == RecordingRole::Camera {
        // After a cut the first file keeps the camera it started with.
        return crate::compositor::recorded_camera(state, writer.file.camera)
            .await
            .map(SourceKey::camera);
    }
    let snapshot = state
        .live_source_switch
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .snapshot(session_id)
        .ok()
        .filter(|snapshot| snapshot.pending.is_none())?;
    let window = snapshot.confirmed.window_id.as_ref();
    let screen = snapshot.confirmed.screen_id.as_ref();
    window
        .map(SourceKey::window)
        .or_else(|| screen.map(SourceKey::screen))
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
) -> Option<FinishedSourceIsoRole> {
    let mut failure = None;
    let mut end_reason = None;
    let mut early_end = None;
    let mut ended_at = None;
    let mut main_ended_alone = false;
    // Plan 198: the recovery latch is process-global and outlives sessions.
    // An incident already latched when this take armed is not a failure of
    // the take (Combined records the same source regardless); only a new
    // incident that exhausts recovery may end this role's file.
    let armed_recovery_epoch = state
        .capture_recovery
        .lock()
        .await
        .terminal_incident_epoch();
    let mut ready_list = OnReadyList::default();
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    loop {
        tick.tick().await;
        #[cfg(test)]
        if writer.file == SourceIsoFile::camera(0)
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
        #[cfg(target_os = "linux")]
        writer.read_last_words(&taps).await;
        #[cfg(target_os = "linux")]
        if let Some(linux) = writer.linux.as_ref() {
            linux.files().check_pace(Instant::now());
            if linux.refused() {
                drop_writer(state, session_id, &taps, writer, NoFile::EncoderLimit).await;
                return None;
            }
            let live = !stop.load(std::sync::atomic::Ordering::Acquire);
            if linux.gave_way() == Some(0) {
                drop_writer(state, session_id, &taps, writer, NoFile::GaveWay { live }).await;
                return None;
            }
            if let Some((frames, origin)) = linux.gave_way().zip(epoch.get().copied()) {
                let end = crate::compositor::source_iso_batch::source_iso_frame_boundary;
                let end = end(origin, fps, frames);
                let (id, stop) = (session_id, stop_at.get().copied());
                let early = report_early_end(state, id, &writer.name, frames, fps, end, stop, live);
                ended_at = Some(end);
                early_end = Some(early);
                end_reason = Some(early.reason(&writer.subject));
                break;
            }
        }
        // Inspect failure before Stop so a simultaneous Stop cannot erase it.
        if let Some(error) = writer
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.terminal_failure())
        {
            failure = Some(format!("{} encoder failed: {error}", writer.subject));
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
        if let Some((frames, boundary)) = writer
            .bridge
            .as_ref()
            .and_then(EncoderBridgeRecordingSession::source_iso_shed_frames)
            .zip(epoch.get().copied())
            .map(|(frames, origin)| {
                let end = crate::compositor::source_iso_batch::source_iso_frame_boundary;
                (frames, end(origin, fps, frames))
            })
            .filter(|(_, boundary)| stop_at.get().is_none_or(|stop_at| boundary <= stop_at))
        {
            let bridge = writer.bridge.as_ref();
            // The writers' own lag limit logs itself where it fires.
            if let Some((late, late_frames)) =
                bridge.and_then(EncoderBridgeRecordingSession::source_iso_shed_by)
            {
                tracing::warn!(
                    file = %writer.subject,
                    late,
                    late_frames,
                    "a separate source file was shed: one encoder fell too far behind the others"
                );
            }
            let early = report_early_end(
                state,
                session_id,
                &writer.name,
                frames,
                fps,
                boundary,
                stop_at.get().copied(),
                !stop.load(std::sync::atomic::Ordering::Acquire),
            );
            ended_at = Some(boundary);
            early_end = Some(early);
            end_reason = Some(early.reason(&writer.subject));
            break;
        }
        if let Some(error) =
            role_audio_tap(&taps, writer.file).and_then(|tap| tap.failure_while_recording(&stop))
        {
            failure = Some(format!("{} audio failed: {error}", writer.subject));
            break;
        }
        if let Some(child) = writer.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) if !stop.load(std::sync::atomic::Ordering::Acquire) => {
                    failure = Some(format!(
                        "{} muxer exited before Stop ({status})",
                        writer.subject
                    ));
                    break;
                }
                Err(error) => {
                    failure = Some(format!("{} muxer failed: {error}", writer.subject));
                    break;
                }
                _ => {}
            }
        }
        // A capture that gave up for good, unless it had when this take armed.
        let gave_up = state.capture_recovery.try_lock().is_ok_and(|recovery| {
            let incident = recovery.terminal_incident_epoch();
            incident.is_some() && incident != armed_recovery_epoch
        });
        if gave_up
            && recorded_source(state, session_id, &writer)
                .await
                .is_some_and(|key| {
                    state.capture_recovery.try_lock().is_ok_and(|recovery| {
                        recovery.source_failed_after_recovery_since(&key, armed_recovery_epoch)
                    })
                })
        {
            failure = Some(format!(
                "{} capture failed after source recovery",
                writer.subject
            ));
            break;
        }
        let removed = match writer.own_camera.as_deref() {
            Some(camera_id) => ready_list.left(state, camera_id).await.then(Instant::now),
            None => state
                .live_source_switch
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .source_removed_at(session_id, writer.file.role == RecordingRole::Camera),
        };
        if let Some(boundary) =
            removed.filter(|removed_at| stop_at.get().is_none_or(|stop_at| removed_at <= stop_at))
        {
            ended_at = Some(boundary);
            early_end = Some(SourceIsoEarlyEnd::SourceRemoved);
            end_reason = Some(SourceIsoEarlyEnd::SourceRemoved.reason(&writer.subject));
            break;
        }
        // A committed removal keeps its earlier boundary even when Stop was
        // requested before this supervisor's next observation.
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            // Without a Stop, Combined's FFmpeg ended by itself and took the
            // audio bus with it. The file keeps what it has; it only has no
            // sound for its last moment.
            ended_at = stop_at.get().copied();
            main_ended_alone = ended_at.is_none();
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
    test_trace_teardown(session_id, writer.file, "boundary-observed");
    let elapsed = epoch.get().map(|epoch| {
        ended_at
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(*epoch)
    });
    let mut duration_ms = elapsed.map(|elapsed| elapsed.as_millis() as i64);
    // How far the file's picture goes, once every encoder has stopped.
    let mut file_elapsed = elapsed;
    #[cfg(target_os = "linux")]
    if let Some(linux) = writer.linux.as_ref() {
        let now = main_ended_alone.then(Instant::now);
        match ended_at.or(now).filter(|_| failure.is_none()) {
            Some(boundary) => linux.stop_at(boundary),
            None => linux.stop(),
        }
    }
    // A bridge ends at its last whole picture, which no Stop dated: the file's
    // own length is its length.
    if main_ended_alone && writer.bridge.is_some() {
        duration_ms = None;
    }
    if let Some(bridge) = writer.bridge.as_ref() {
        if failure.is_none()
            && let Some(boundary) = ended_at
        {
            bridge.stop_at(boundary);
        } else {
            bridge.stop();
        }
    }
    // One slow picture after Stop ends the file at the picture before it.
    let kept_frames = writer
        .bridge
        .as_ref()
        .map(EncoderBridgeRecordingSession::source_iso_shed_reader);
    let short_end = || {
        let (origin, ended_at) = epoch.get().copied().zip(ended_at)?;
        source_iso_short_end(kept_frames.as_ref()?(), fps, origin, ended_at)
    };
    // The bus intentionally trails capture by its playout delay. Keep this
    // role's tap open until the real samples covering its source boundary have
    // arrived; closing at Stop would replace the last ~150ms with apad silence.
    if failure.is_none()
        && !main_ended_alone
        && let (Some(tap), Some(elapsed)) = (role_audio_tap(&taps, writer.file), elapsed)
    {
        let required_frames =
            source_iso_audio_boundary_frames(writer.file.role, elapsed, track_shift_ms);
        let needed_frames = || {
            let elapsed = short_end().map_or(elapsed, |(_, elapsed)| elapsed);
            source_iso_file_sound_frames(elapsed, track_shift_ms)
        };
        if let Err(error) =
            wait_for_source_iso_audio_boundary(tap, required_frames, needed_frames).await
        {
            failure.get_or_insert(error);
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, writer.file, "after-audio-coverage");
    let file = writer.file;
    let subject = writer.subject.clone();
    let closing_taps = taps.clone();
    let tap_close = tokio::task::spawn_blocking(move || {
        role_audio_tap(&closing_taps, file).map(SourceAudioTap::close)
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
        if let Some((frames, elapsed)) = short_end().filter(|_| failure.is_none()) {
            duration_ms = Some(elapsed.as_millis() as i64);
            file_elapsed = Some(elapsed);
            if let Some(tap) = role_audio_tap(&taps, file) {
                tap.file_needs_frames(source_iso_file_sound_frames(elapsed, track_shift_ms));
            }
            // A file whose source was turned off keeps that reason, and one the
            // user heard about is not named twice.
            if matches!(early_end, None | Some(SourceIsoEarlyEnd::JustBeforeStop))
                && let Some(origin) = epoch.get().copied()
            {
                let (end, stop) = (origin + elapsed, stop_at.get().copied());
                let name = &writer.name;
                let early =
                    report_early_end(state, session_id, name, frames, fps, end, stop, false);
                early_end = Some(early);
                end_reason = Some(early.reason(&subject));
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(mut linux) = writer.linux.take() {
        let joined = tokio::task::spawn_blocking(move || {
            linux.join();
            linux
        })
        .await;
        match joined {
            Ok(linux)
                if linux.refused() || (linux.wrote_nothing() && linux.failure().is_none()) =>
            {
                // Nobody reads its sound any more, so Stop doesn't wait for it.
                if let Some(tap) = role_audio_tap(&taps, file) {
                    tap.request_abort();
                }
                let _ = tap_close.await;
                let why = if linux.refused() {
                    NoFile::EncoderLimit
                } else if linux.gave_way().is_some() {
                    NoFile::GaveWay { live: false }
                } else {
                    NoFile::TooShort
                };
                drop_writer(state, session_id, &taps, writer, why).await;
                return None;
            }
            Ok(linux) => {
                if let Some(error) = linux.failure() {
                    failure.get_or_insert(format!("{subject} encoder failed: {error}"));
                }
                // It could not write all it owed at Stop: it keeps what it has.
                if let Some(frames) = linux.gave_way().filter(|_| early_end.is_none()) {
                    let length = Duration::from_millis(frames * 1_000 / u64::from(fps.max(1)));
                    let stop = stop_at.get().copied();
                    let end = epoch
                        .get()
                        .map_or_else(Instant::now, |origin| *origin + length);
                    let name = &writer.name;
                    let early =
                        report_early_end(state, session_id, name, frames, fps, end, stop, false);
                    early_end = Some(early);
                    end_reason = Some(early.reason(&subject));
                    duration_ms = Some(length.as_millis() as i64);
                    file_elapsed = Some(length);
                }
            }
            Err(error) => {
                failure.get_or_insert(format!("Encoder teardown failed: {error}"));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-bridge-reap");
    // What the bus could not bring before it ended is silent at the file's end.
    if failure.is_none()
        && !main_ended_alone
        && let (Some(tap), Some(elapsed)) = (role_audio_tap(&taps, file), file_elapsed)
    {
        wait_for_bus_end_after_stop(tap, &stop).await;
        // A positive offset opens the track with silence of its own, so the file
        // ends that much earlier in the bus's sound.
        let end = source_iso_audio_boundary_frames(file.role, elapsed, track_shift_ms)
            .min(source_iso_file_sound_frames(elapsed, track_shift_ms));
        let missing = tap.missing_at_end(end);
        if missing.frames() > 0 {
            tracing::warn!(
                file = %subject,
                not_reached_ms = missing.not_reached / 48,
                lost_ms = missing.lost / 48,
                "a separate source file has no sound for its last moment"
            );
        }
        if missing.not_reached > UNREACHED_SOUND_LIMIT {
            failure = Some(SOUND_NEVER_CAME.into());
        } else if missing.frames() > 0
            && matches!(early_end, None | Some(SourceIsoEarlyEnd::JustBeforeStop))
            && let Some(origin) = epoch.get().copied()
        {
            let sound = elapsed.saturating_sub(Duration::from_millis(missing.frames() / 48));
            let (end, stop) = (origin + sound, stop_at.get().copied());
            // Up to half a second nobody hears, so the log above is enough.
            if shed_or_just_before_stop(end, stop) == SourceIsoEarlyEnd::Shed {
                let frames = (sound.as_millis() as u64 * u64::from(fps) / 1_000).max(1);
                let name = &writer.name;
                let early =
                    report_early_end(state, session_id, name, frames, fps, end, stop, false);
                early_end = Some(early);
                end_reason = Some(early.reason(&subject));
            }
        }
    }
    if let Err(error) = tap_close.await {
        failure.get_or_insert(format!("Audio teardown failed: {error}"));
    }
    if let Some(error) =
        role_audio_tap(&taps, writer.file).and_then(SourceAudioTap::failure_after_end)
    {
        failure.get_or_insert(error);
    }
    let sound_shortfall = if failure.is_none()
        && !main_ended_alone
        && let (Some(tap), Some(elapsed)) = (role_audio_tap(&taps, file), file_elapsed)
    {
        let end = source_iso_audio_boundary_frames(file.role, elapsed, track_shift_ms)
            .min(source_iso_file_sound_frames(elapsed, track_shift_ms));
        tap.forced_sound_shortfall(end, UNSEEN_SHORTFALL_FRAMES)
            .map(|shortfall| SeparateFileSoundReport {
                file_name: writer.name.clone(),
                shortfall,
            })
    } else {
        None
    };
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-audio-close");
    let mut muxer_exit_code = None;
    if let Some(child) = writer.child.as_mut() {
        match tokio::time::timeout(ISO_MUXER_EXIT_GRACE, child.wait()).await {
            Ok(Ok(status)) => {
                muxer_exit_code = status.code();
                if let Some(error) = muxer_exit_failure(&subject, status) {
                    failure.get_or_insert(error);
                }
            }
            Ok(Err(error)) => {
                failure.get_or_insert(format!("Could not reap {} muxer: {error}", subject));
            }
            Err(_) => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                failure.get_or_insert(format!("{} muxer exceeded its stop deadline", subject));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-muxer-reap");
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
                if actual > 0 && duration_ms.is_none_or(|expected| actual + 250 >= expected) =>
            {
                duration_ms.get_or_insert(actual);
            }
            Ok(Some(actual)) => {
                failure = Some(format!(
                    "{} artifact ended at {actual}ms, before its expected {}ms boundary",
                    subject,
                    duration_ms.unwrap_or_default()
                ));
            }
            _ => {
                failure = Some(format!(
                    "{} artifact duration could not be verified",
                    subject
                ));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-duration-probe");
    // Bind closed content before any publication-path change. A crash between
    // no-replace rename publication and DB commit still has the same durable object.
    if let Err(error) = state
        .database
        .bind_source_iso_capture(&file.session_id(session_id), &writer.mkv_path)
    {
        failure.get_or_insert(format!(
            "Could not bind {} recovery media: {error}",
            subject
        ));
    }
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-ownership-bind");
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
                if let Err(error) = state
                    .database
                    .set_source_iso_capture_path(&file.session_id(session_id), &writer.mkv_path)
                {
                    failure = Some(format!(
                        "Could not persist published {} path: {error}",
                        subject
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
                    subject
                ));
            }
        }
    }
    #[cfg(test)]
    test_trace_teardown(session_id, file, "after-publication");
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
        let level = if early_end == SourceIsoEarlyEnd::JustBeforeStop {
            crate::protocol::HealthLevel::Info
        } else {
            crate::protocol::HealthLevel::Warn
        };
        let _ = state.database.add_session_log(
            &file.session_id(session_id),
            level,
            early_end.outcome(),
            reason,
            None,
        );
    }
    Some(FinishedSourceIsoRole {
        file,
        subject,
        mkv_path: writer.mkv_path.clone(),
        outcome: failure.map_or(Ok(()), Err),
        duration_ms,
        fps,
        end_reason,
        early_end,
        expect_audio: role_audio_tap(&taps, file).is_some(),
        muxer_exit_code,
        failure_reported,
        sound_shortfall,
    })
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
                    .find(|writer| writer.file == SourceIsoFile::camera(0))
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
            // Combined is recording by now, and no file of its own stops it:
            // the supervisor ends the one file and says so.
            if writer.follows_main() {
                continue;
            }
            if writer.refused_for_encoder_limit() {
                continue;
            }
            if let Some(error) = role_audio_tap(&runtime.taps, writer.file)
                .and_then(SourceAudioTap::terminal_failure)
            {
                bail!(
                    "{} audio tap failed during startup: {error}",
                    writer.subject
                );
            }
            if let Some(error) = writer
                .bridge
                .as_ref()
                .and_then(EncoderBridgeRecordingSession::terminal_failure)
            {
                bail!("{} encoder failed during startup: {error}", writer.subject);
            }
            if let Some(child) = writer.child.as_mut()
                && let Some(status) = child
                    .try_wait()
                    .context("Inspect ISO muxer before startup commit")?
            {
                bail!("{} muxer exited during startup ({status})", writer.subject);
            }
        }
        Ok(())
    }

    /// Combined records, so the files may open their encoders after its own.
    #[cfg(target_os = "linux")]
    pub(crate) fn follow_main(
        &self,
        bridge: &Arc<crate::recording_timeline::BridgeStartupTrace>,
        ffmpeg: &crate::recording::FfmpegProgressBeacon,
    ) {
        let writers = &self.runtime.as_ref().expect("armed guard").writers;
        let Some(linux) = writers.iter().find_map(|writer| writer.linux.as_ref()) else {
            return;
        };
        let (bridge, trace, ffmpeg) = (bridge.clone(), bridge.clone(), ffmpeg.clone());
        linux.files().follow(MainRecording {
            encodes: Box::new(move || ffmpeg.media_micros() > 0),
            picture_age: Box::new(move || trace.first_picture_age()),
            missed_ticks: Box::new(move || bridge.missed_ticks()),
        });
    }

    pub async fn wait_until_ready(&mut self) -> Result<()> {
        self.validate_health()?;
        let runtime = self.runtime.as_mut().expect("armed guard");
        for writer in &mut runtime.writers {
            if let Some(bridge) = writer.bridge.as_mut()
                && let Err(error) = bridge.wait_until_ready().await
                && !bridge.refused_for_encoder_limit()
            {
                return Err(error);
            }
        }
        let (refused, kept) = std::mem::take(&mut runtime.writers)
            .into_iter()
            .partition(SourceIsoWriter::refused_for_encoder_limit);
        runtime.writers = kept;
        for writer in refused {
            let (id, taps) = (&runtime.session_id, &runtime.taps);
            drop_writer(&self.state, id, taps, writer, NoFile::EncoderLimit).await;
        }
        #[cfg(target_os = "linux")]
        for (file, subject, error) in std::mem::take(&mut runtime.left_out) {
            let (id, taps) = (&runtime.session_id, &runtime.taps);
            let place = runtime
                .writers
                .iter()
                .position(|writer| writer.file == file);
            if let Some(place) = place {
                release_writer(taps, runtime.writers.remove(place)).await;
            } else if let Some(tap) = role_audio_tap(taps, file) {
                tap.request_abort();
                let _ = crate::fifo::cleanup(tap.path());
            }
            let message = format!("{subject} muxer failed: {error}");
            drop_row(&self.state, id, file, Some((HEALTH_ROLE_FAILED, message)));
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

/// Whether the user hears that a file ends at `end`. While the take records
/// there is no Stop to measure against, so they always do.
fn shed_or_just_before_stop(end: Instant, stop_at: Option<Instant>) -> SourceIsoEarlyEnd {
    match stop_at {
        Some(stop) if stop.saturating_duration_since(end) <= UNSEEN_SHORTFALL => {
            SourceIsoEarlyEnd::JustBeforeStop
        }
        _ => SourceIsoEarlyEnd::Shed,
    }
}

/// A separate file ended early with `frames` in it, at `end`: tells the user,
/// or only the log when nobody would see the difference.
#[allow(clippy::too_many_arguments)]
fn report_early_end(
    state: &AppState,
    session_id: &str,
    file: &str,
    frames: u64,
    fps: u32,
    end: Instant,
    stop_at: Option<Instant>,
    live: bool,
) -> SourceIsoEarlyEnd {
    let early_end = shed_or_just_before_stop(end, stop_at);
    if early_end == SourceIsoEarlyEnd::JustBeforeStop {
        tracing::info!(
            file,
            frames,
            missing_ms = stop_at.map(|stop| stop.saturating_duration_since(end).as_millis() as u64),
            "a separate source file ended just before Stop"
        );
    } else if frames > 0 {
        // A file with no picture is empty and says so itself.
        let _ = crate::recording::emit_health_event(
            state,
            Some(session_id),
            crate::protocol::HealthLevel::Warn,
            HEALTH_SHED,
            &shed_message(file, frames, fps, live),
        );
    }
    early_end
}

impl SourceIsoWriter {
    /// A Linux file: it follows Combined, which never waits for it.
    fn follows_main(&self) -> bool {
        cfg!(target_os = "linux")
    }

    /// An FFmpeg that can't open its encoder closes its inputs, then exits, and
    /// says why in its log. Reads that log to the end before anything else
    /// calls it a failure.
    #[cfg(target_os = "linux")]
    async fn read_last_words(&mut self, taps: &SourceAudioTaps) {
        let Some(linux) = self.linux.as_ref() else {
            return;
        };
        let exited = |child: &mut tokio::process::Child| matches!(child.try_wait(), Ok(Some(_)));
        let in_trouble = linux.failure().is_some()
            || role_audio_tap(taps, self.file).is_some_and(|tap| tap.terminal_failure().is_some())
            || self.child.as_mut().is_some_and(exited);
        if !in_trouble {
            return;
        }
        if let (Some(task), Some(child)) = (self.stderr_task.take(), self.child.as_mut()) {
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
        }
    }

    fn refused_for_encoder_limit(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(EncoderBridgeRecordingSession::refused_for_encoder_limit)
    }
}

/// Why a file that was planned is not there.
enum NoFile {
    /// The computer has no encoder left for it.
    EncoderLimit,
    /// It gave way before its first picture.
    #[cfg(target_os = "linux")]
    GaveWay { live: bool },
    /// Its recording ended before its first picture: at Stop, or because its
    /// source left.
    #[cfg(target_os = "linux")]
    TooShort,
}

/// Nothing of the file is left, and the take goes without it.
async fn drop_writer(
    state: &AppState,
    session_id: &str,
    taps: &SourceAudioTaps,
    writer: SourceIsoWriter,
    why: NoFile,
) {
    let (file, subject) = (writer.file, &writer.subject);
    let notice = match why {
        // The apps' words for the limit speak of a camera.
        NoFile::EncoderLimit if file.role == RecordingRole::Screen => Some((
            HEALTH_ROLE_FAILED,
            format!("{subject} encoder failed: this computer can't encode another video"),
        )),
        NoFile::EncoderLimit => Some((
            HEALTH_ENCODER_LIMIT,
            format!(
                "{subject} has no separate file: this computer can't encode another video at the same time."
            ),
        )),
        #[cfg(target_os = "linux")]
        NoFile::GaveWay { live } => Some((HEALTH_SHED, shed_message(&writer.name, 0, 1, live))),
        #[cfg(target_os = "linux")]
        NoFile::TooShort => {
            state.emit_log(
                "info",
                format!("{subject}: its recording ended before its file had a picture."),
            );
            None
        }
    };
    release_writer(taps, writer).await;
    drop_row(state, session_id, file, notice);
}

/// Ends the file's muxer and takes back all it had on disk.
async fn release_writer(taps: &SourceAudioTaps, mut writer: SourceIsoWriter) {
    if let Some(tap) = role_audio_tap(taps, writer.file) {
        tap.request_abort();
    }
    if let Some(mut child) = writer.child.take() {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    }
    if writer.video_fifo_owned {
        let _ = crate::fifo::cleanup(&writer.video_fifo);
    }
    if let Some(path) = &writer.audio_fifo {
        let _ = crate::fifo::cleanup(path);
    }
    // Its own private folder, with at most a header in it.
    let _ = std::fs::remove_file(&writer.mkv_path);
    remove_empty_capture_directory(&writer.mkv_path);
}

fn drop_row(
    state: &AppState,
    session_id: &str,
    file: SourceIsoFile,
    notice: Option<(&str, String)>,
) {
    if let Err(error) = state
        .database
        .drop_refused_source_iso_session(&file.session_id(session_id))
    {
        state.emit_log(
            "warn",
            format!("Could not drop the {} row: {error:#}", file.slug()),
        );
    }
    if let Some((code, message)) = notice {
        let level = crate::protocol::HealthLevel::Warn;
        let _ = crate::recording::emit_health_event(state, Some(session_id), level, code, &message);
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
        let iso_session_id = role.file.session_id(combined_session_id);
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
                Some(format!("{} file was missing after Stop.", role.subject)),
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
                    role.file.slug(),
                    role.mkv_path.display()
                ),
            );
            continue;
        }
        if let Some(reason) = finalization_error {
            if !(role.failure_reported && role.outcome.is_err()) {
                // The event rides the Combined session, so it names its file
                // (the Studio's toast reads the role from it).
                let suffix = role.subject.as_str();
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
    fn the_shed_notice_names_the_file_with_its_real_end() {
        assert_eq!(
            shed_message("Screen", 120, 30, true),
            "Your computer couldn't keep up. The Screen file ends at 0:04. Your main recording keeps going."
        );
        assert_eq!(
            shed_message("Camera", 111_750, 30, false),
            "Your computer couldn't keep up. The Camera file ends at 1:02:05."
        );
        assert_eq!(
            shed_message("Desk", 119, 30, true),
            "Your computer couldn't keep up. The Desk file ends at 0:03. Your main recording keeps going."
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
                        &SourceIsoPlan::of_cameras(true, &["1"]).reservations(&combined),
                    )
                    .unwrap();
            }
            let foreign = iso_video_fifo_path(&id, RecordingRole::Screen.into());
            std::fs::write(&foreign, b"foreign FIFO pathname").unwrap();
            #[cfg(target_os = "linux")]
            let linux_encoder = crate::recording::select_linux_h264_encoder(
                crate::recording::LinuxH264EncoderPreference::OpenH264,
                None,
                None,
            )
            .unwrap();
            let result = start_source_iso_writers(
                SourceIsoStartParams {
                    state: &state,
                    session_id: &id,
                    plan: SourceIsoPlan::of_cameras(true, &["1"]),
                    combined_mkv_path: &combined,
                    ffmpeg_path: "must-never-spawn",
                    video: &params.output.video,
                    video_output: EncoderBridgeVideoOutput::RawYuv420p,
                    frame_stores: CompositorSourceIsoFrameStores::new(true, Vec::new()),
                    video_epoch: Arc::new(Default::default()),
                    bitrate_kbps: 8000,
                    input_topology: Default::default(),
                    track_shift_ms: 0,
                    keep_original_media: true,
                    start_barrier: None,
                    #[cfg(target_os = "linux")]
                    linux_encoder: &linux_encoder,
                },
                Arc::new(SourceAudioTaps::default()),
            );
            #[cfg(not(target_os = "linux"))]
            assert!(result.is_err());
            // Plan 279 M12: on Linux the take goes on without those files.
            #[cfg(target_os = "linux")]
            {
                let mut guard = result.unwrap();
                guard.wait_until_ready().await.unwrap();
                let runtime = guard.runtime.as_ref().unwrap();
                assert!(runtime.writers.is_empty() && runtime.left_out.is_empty());
                let events = state.database.list_health_events(&id).unwrap();
                let said = |start: &str| {
                    let mut events = events.iter();
                    events.any(|event| {
                        event.code == HEALTH_ROLE_FAILED && event.message.starts_with(start)
                    })
                };
                assert!(said("Screen muxer failed: "), "{events:?}");
                assert!(said("Camera muxer failed: "), "{events:?}");
                for file in ["screen", "camera"] {
                    let row = format!("{id}-{file}");
                    assert!(!state.database.session_exists(&row).unwrap());
                }
                assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
            }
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

    #[cfg(target_os = "linux")]
    const STAND_IN_PICTURE: usize = 320 * 180 * 3 / 2;

    /// What Combined does during a [`LinuxTake`].
    #[cfg(target_os = "linux")]
    enum MainInTake {
        Records,
        /// It has no new pictures while the last camera is recorded.
        MissesPictures,
        /// Its FFmpeg ends without a Stop.
        EndsByItself,
    }

    /// A finished Linux take of the Screen and three cameras (Desk, Overhead and
    /// Side), 320x180 at 30 fps.
    #[cfg(target_os = "linux")]
    struct LinuxTake {
        state: AppState,
        id: String,
        directory: PathBuf,
        combined: PathBuf,
    }

    #[cfg(target_os = "linux")]
    impl LinuxTake {
        /// A file's stand-in for FFmpeg does `opens` before it opens its input and
        /// `encoder` between its first picture and the rest: shell words with the
        /// file's name in `$last`. It leaves with sound unread, as a real one does
        /// at a file's end.
        async fn record(seconds: f64, opens: &str, encoder: &str, main: MainInTake) -> Self {
            use crate::compositor::source_iso_batch::CAMERA;
            use crate::compositor::{CompositorPixelFormat, SourceIsoCameraLeg};
            use std::os::unix::fs::PermissionsExt;
            use std::sync::atomic::{AtomicU64, Ordering};
            const PICTURE: usize = STAND_IN_PICTURE;
            let state = test_state();
            let params = base_params();
            let id = format!("iso-linux-{}", uuid::Uuid::new_v4());
            let directory = std::env::temp_dir().join(&id);
            std::fs::create_dir(&directory).unwrap();
            let script = |name: &str, text: String| {
                let path = directory.join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{text}")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path.display().to_string()
            };
            let ffmpeg = script(
                "ffmpeg",
                format!(
                    r#"for a; do [ "$last" = -i ] && sound=${{sound-$a}} && in=$a; last=$a; done
picture() {{ head -c {PICTURE} <&3; }}
exec 4<"$sound"
{opens}
exec 3<"$in"
picture >"$last"
{encoder}
cat <&3 >>"$last"
"#
                ),
            );
            script(
                "ffprobe",
                format!(
                    r#"for a; do last=$a; done
echo "$(stat -Lc %s "${{last#file:}}")" | awk '{{ printf "{{\"format\":{{\"duration\":\"%.3f\"}}}}", $1 / {PICTURE} / 30 }}'
"#
                ),
            );
            let combined = directory.join("take.mkv");
            state
                .database
                .create_session(&crate::storage::NewSession {
                    id: id.clone(),
                    title: "Linux files".into(),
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
            let plan = SourceIsoPlan::of_cameras(true, &["Desk", "Overhead", "Side"]);
            state
                .database
                .reserve_source_iso_sessions(&id, &plan.reservations(&combined))
                .unwrap();
            let last_camera = CAMERA + plan.cameras.len() - 1;
            let legs = plan.cameras.iter().map(|camera| SourceIsoCameraLeg {
                camera_id: camera.id.clone(),
                size: (320, 180),
            });
            let frame_stores = CompositorSourceIsoFrameStores::new(true, legs.collect());
            let taps = Arc::new(prepare_source_audio_taps(&id, &plan).unwrap());
            // More sound than a pipe holds: enough for the take, unless Combined
            // ends by itself and the sound with it.
            let ends_by_itself = matches!(main, MainInTake::EndsByItself);
            let sound = if ends_by_itself { 1 } else { 10 };
            taps.offer_chunk(&vec![0.0; sound * 96_000], None);
            let linux_encoder = crate::recording::select_linux_h264_encoder(
                crate::recording::LinuxH264EncoderPreference::OpenH264,
                None,
                None,
            )
            .unwrap();
            let video = VideoSettings {
                width: 320,
                height: 180,
                fps: 30,
                ..params.output.video.clone()
            };
            let video_epoch = Arc::new(std::sync::OnceLock::new());
            let mut guard = start_source_iso_writers(
                SourceIsoStartParams {
                    state: &state,
                    session_id: &id,
                    plan,
                    combined_mkv_path: &combined,
                    ffmpeg_path: &ffmpeg,
                    video: &video,
                    video_output: EncoderBridgeVideoOutput::RawYuv420p,
                    linux_encoder: &linux_encoder,
                    frame_stores: frame_stores.clone(),
                    video_epoch: video_epoch.clone(),
                    bitrate_kbps: 8000,
                    input_topology: Default::default(),
                    track_shift_ms: 0,
                    keep_original_media: true,
                    start_barrier: None,
                },
                taps,
            )
            .unwrap();
            let runtime = guard.runtime.as_ref().unwrap();
            let files = runtime.writers[0].linux.as_ref().unwrap().files().clone();
            let missed = Arc::new(AtomicU64::new(0));
            let missed_ticks = missed.clone();
            files.follow(MainRecording {
                encodes: Box::new(|| true),
                picture_age: Box::new(Duration::default),
                missed_ticks: Box::new(move || missed_ticks.load(Ordering::Acquire)),
            });
            guard.wait_until_ready().await.unwrap();
            let runtime = guard.commit();
            let origin = Instant::now();
            video_epoch.set(origin).unwrap();
            let cameras = frame_stores.cameras.iter().map(|camera| &camera.store);
            let stores: Vec<_> = std::iter::once(&frame_stores.screen)
                .chain(cameras)
                .collect();
            let length = Duration::from_secs_f64(seconds);
            let mut sequence = 0;
            while origin.elapsed() < length {
                sequence += 1;
                for store in &stores {
                    store.lock().unwrap().publish(
                        sequence,
                        320,
                        180,
                        CompositorPixelFormat::yuv420p_cpu_buffer(),
                        Instant::now(),
                        vec![sequence as u8; PICTURE],
                    );
                }
                if matches!(main, MainInTake::MissesPictures)
                    && frame_stores.batches.membership().active[last_camera]
                {
                    missed.fetch_add(1, Ordering::AcqRel);
                }
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
            if !ends_by_itself {
                runtime.request_stop_at(origin + length);
            }
            runtime.finish(&state).await;
            Self {
                state,
                id,
                directory,
                combined,
            }
        }

        fn said(&self, code: &str) -> Vec<String> {
            let events = self.state.database.list_health_events(&self.id).unwrap();
            let events = events.into_iter().filter(|event| event.code == code);
            events.map(|event| event.message).collect()
        }

        /// The whole pictures in a file, or `None` when nothing is left of it.
        fn pictures(&self, file: SourceIsoFile) -> Option<usize> {
            let row = format!("{}-{}", self.id, file.slug());
            let kept = self.state.database.session_exists(&row).unwrap();
            let bytes = std::fs::metadata(recording_role_mkv_path(&self.combined, file));
            assert_eq!(bytes.is_ok(), kept, "{row}");
            let bytes = bytes.ok()?.len() as usize;
            assert_eq!(bytes % STAND_IN_PICTURE, 0, "{row}");
            Some(bytes / STAND_IN_PICTURE)
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for LinuxTake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    /// Plan 279 M12: on Linux one file whose encoder can't open and one whose
    /// encoder is too slow cost the take exactly those two, by name.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_linux_files_trouble_is_its_own() {
        // Camera 3 is refused after it has read a picture, as a real one is, and
        // camera 2 needs 80 ms a picture.
        let take = LinuxTake::record(
            5.0,
            "",
            r#"case "$last" in *camera-3*)
  echo "[error] [vost#0:0/libopenh264 @ 0x1] Error while opening encoder - maybe incorrect parameters" >&2
  exit 187;;
esac
echo "videorc-iso-in=0" >&2
case "$last" in *camera-2*)
  while picture >"$last.one" && [ -s "$last.one" ]; do
    cat "$last.one" >>"$last"; sleep 0.08
  done
  rm "$last.one";;
esac"#,
            MainInTake::Records,
        )
        .await;
        assert_eq!(take.said(HEALTH_ROLE_FAILED), [""; 0]);
        let limit = take.said(HEALTH_ENCODER_LIMIT);
        assert_eq!(limit.len(), 1, "{limit:?}");
        assert!(
            limit[0].starts_with("Camera (Side) has no separate file"),
            "{limit:?}"
        );
        assert_eq!(take.pictures(SourceIsoFile::camera(2)), None);
        let shed = take.said(HEALTH_SHED);
        assert_eq!(shed.len(), 1, "{shed:?}");
        assert!(
            shed[0].contains("The Overhead file ends at 0:0"),
            "{shed:?}"
        );
        assert!(
            shed[0].ends_with("Your main recording keeps going."),
            "{shed:?}"
        );
        for whole in [RecordingRole::Screen.into(), SourceIsoFile::camera(0)] {
            let pictures = take.pictures(whole).unwrap();
            assert!((150..=151).contains(&pictures), "{pictures}");
        }
        let short = take.pictures(SourceIsoFile::camera(1)).unwrap();
        assert!((15..120).contains(&short), "{short}");
    }

    /// Plan 279 M12: a file can end before its first picture, while it waits for
    /// the encoders before it. Its notice says 0:00 and nothing is left of it.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_linux_file_that_ends_before_its_first_picture_says_so() {
        // Every encoder needs 1.9 s to open, one after the other. Combined is in
        // trouble, so the last camera goes at 5 s: 0.7 s before its turn. The
        // others are late, and whole.
        let encoder = "sleep 1.9\necho videorc-iso-in=0 >&2";
        let take = LinuxTake::record(6.5, "", encoder, MainInTake::MissesPictures).await;
        assert_eq!(
            take.said(HEALTH_SHED),
            [
                "Your computer couldn't keep up. The Side file ends at 0:00. Your main recording keeps going."
            ]
        );
        assert_eq!(take.said(HEALTH_ROLE_FAILED), [""; 0]);
        assert_eq!(take.said(HEALTH_ENCODER_LIMIT), [""; 0]);
        assert_eq!(take.pictures(SourceIsoFile::camera(2)), None);
        let cameras = [0, 1].map(SourceIsoFile::camera);
        for whole in std::iter::once(RecordingRole::Screen.into()).chain(cameras) {
            let pictures = take.pictures(whole).unwrap();
            assert!((195..=196).contains(&pictures), "{pictures}");
        }

        // Stop at 1 s: 2 s later the last camera's FFmpeg still reads nothing.
        let opens = r#"case "$last" in *camera-3*) sleep 4;; esac"#;
        let encoder = "echo videorc-iso-in=0 >&2";
        let take = LinuxTake::record(1.0, opens, encoder, MainInTake::Records).await;
        assert_eq!(
            take.said(HEALTH_SHED),
            ["Your computer couldn't keep up. The Side file ends at 0:00."]
        );
        assert_eq!(take.said(HEALTH_ROLE_FAILED), [""; 0]);
        assert_eq!(take.pictures(SourceIsoFile::camera(2)), None);
        for whole in std::iter::once(RecordingRole::Screen.into()).chain(cameras) {
            let pictures = take.pictures(whole).unwrap();
            assert!((30..=31).contains(&pictures), "{pictures}");
        }
    }

    /// Combined's FFmpeg ends by itself, and the sound with it. The files beside
    /// it are kept, also one whose encoder is still behind.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_linux_files_outlive_a_main_recording_that_ends_by_itself() {
        // At the end camera 3's encoder is still opening: it owes the whole file.
        let encoder = r#"case "$last" in *camera-3*) sleep 2.4;; esac
echo "videorc-iso-in=0" >&2"#;
        let take = LinuxTake::record(2.0, "", encoder, MainInTake::EndsByItself).await;
        assert_eq!(take.said(HEALTH_ROLE_FAILED), [""; 0]);
        assert_eq!(take.said(HEALTH_SHED), [""; 0]);
        let cameras = [0, 1, 2].map(SourceIsoFile::camera);
        for whole in std::iter::once(RecordingRole::Screen.into()).chain(cameras) {
            let pictures = take.pictures(whole).unwrap();
            assert!((60..=75).contains(&pictures), "{pictures}");
        }
    }

    /// The sound a file waits for comes only after a Stop. When Combined's FFmpeg
    /// ended by itself, the audio bus is gone and the file is kept without it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_waits_for_sound_only_after_a_stop() {
        use std::os::unix::fs::PermissionsExt;
        let file = SourceIsoFile::camera(0);
        // When Stop came, the microphone's offset, the sound the bus brought,
        // whether it still goes on after that and says at its end what it lost,
        // whether the file is kept and whether the user is told.
        for (stop_ms, track_shift_ms, sound_ms, bus_goes_on, whole, said) in [
            (None, 0, 0, false, true, false),
            (Some(400), 0, 0, false, true, false),
            (Some(1_000), 0, 0, false, true, true),
            (Some(2_100), 0, 0, false, false, false),
            (Some(1_000), 0, 1_100, true, true, true),
            // The bus ends with the sound up to 1 s in the file.
            (Some(1_000), 600, 400, false, true, false),
        ] {
            let state = test_state();
            let id = format!("iso-end-{}", uuid::Uuid::new_v4());
            let directory = std::env::temp_dir().join(&id);
            std::fs::create_dir(&directory).unwrap();
            let captured = directory.join("captured.mkv");
            let kept = directory.join("kept.mkv");
            std::fs::write(&captured, b"media").unwrap();
            let ffprobe = directory.join("ffprobe");
            let answer = r#"{"format":{"duration":"9.0"}}"#;
            std::fs::write(&ffprobe, format!("#!/bin/sh\necho '{answer}'\n")).unwrap();
            std::fs::set_permissions(&ffprobe, std::fs::Permissions::from_mode(0o755)).unwrap();
            let row = file.session_id(&id);
            session_row(&state, &id, "Take", &directory.join("take.mkv"));
            session_row(&state, &row, "Camera", &captured);
            state
                .database
                .set_session_take_role(&row, &id, "camera")
                .unwrap();
            let sound = iso_audio_fifo_path(&id, file);
            crate::fifo::create_audio_new(&sound).unwrap();
            let taps = Arc::new(SourceAudioTaps {
                microphones: vec![SourceAudioTap::spawn(sound.clone(), file.slug())],
                system: None,
            });
            for _ in 0..sound_ms / 10 {
                taps.offer_rest(&[0.0; 960], None);
            }
            if bus_goes_on {
                let bus = taps.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    let mut lost = crate::source_audio_tap::LostSound::default();
                    lost.add(4_800, 40_000);
                    bus.note_lost(lost, Default::default());
                    bus.end_sound();
                });
            } else {
                taps.end_sound();
            }
            let mut events = state.events.subscribe();
            let muxer = tokio::process::Command::new("cat")
                .arg(&sound)
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let writer = SourceIsoWriter {
                file,
                subject: "Camera".into(),
                name: "Camera".into(),
                own_camera: None,
                mkv_path: captured.clone(),
                intended_mkv_path: kept.clone(),
                video_fifo: directory.join("video"),
                video_fifo_owned: false,
                audio_fifo: Some(sound),
                bridge: None,
                #[cfg(target_os = "linux")]
                linux: None,
                pid: muxer.id().unwrap(),
                child: Some(muxer),
                stderr_task: None,
                reader_resume_task: None,
            };
            let origin = Instant::now();
            let set = |at: Instant| Arc::new(std::sync::OnceLock::from(at));
            let role = supervise_role(
                writer,
                &state,
                &id,
                taps,
                Arc::new(std::sync::atomic::AtomicBool::new(true)),
                match stop_ms {
                    Some(stop) => set(origin + Duration::from_millis(stop)),
                    None => Arc::default(),
                },
                set(origin),
                30,
                track_shift_ms,
                &directory.join("ffmpeg").display().to_string(),
            )
            .await
            .unwrap();
            let took = origin.elapsed();
            if whole {
                assert_eq!(role.outcome, Ok(()));
            } else {
                let failure = role.outcome.unwrap_err();
                assert!(failure.starts_with("Audio bus ended"), "{failure}");
            }
            assert_eq!((captured.exists(), kept.exists()), (!whole, whole));
            assert!(
                took < Duration::from_secs(1),
                "nothing to wait for: {took:?}"
            );
            // More than half a second without sound is said once, also when the
            // bus says so only as it ends; the file is as long as its picture.
            assert_eq!(role.early_end, said.then_some(SourceIsoEarlyEnd::Shed));
            let mut told = 0;
            while let Ok(event) = events.try_recv() {
                told += usize::from(format!("{event:?}").contains("The Camera file ends at 0:00"));
            }
            assert_eq!(told, usize::from(said), "Stop at {stop_ms:?} ms");
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_iso_second_tap_creation_failure_retires_first_without_deleting_collision() {
        let id = format!("tap-failure-{}", uuid::Uuid::new_v4());
        let screen = iso_audio_fifo_path(&id, RecordingRole::Screen.into());
        let camera = iso_audio_fifo_path(&id, RecordingRole::Camera.into());
        std::fs::write(&camera, b"foreign file").unwrap();
        let plan = SourceIsoPlan::of_cameras(true, &["1"]);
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

    #[test]
    fn the_sound_a_file_needs_follows_its_track_shift() {
        let elapsed = Duration::from_millis(1_100);
        assert_eq!(source_iso_file_sound_frames(elapsed, 0), 52_800);
        assert_eq!(source_iso_file_sound_frames(elapsed, 200), 43_200);
        assert_eq!(source_iso_file_sound_frames(elapsed, -200), 62_400);
        assert_eq!(source_iso_file_sound_frames(elapsed, 2_000), 0);
    }

    /// Every event the user would see for a file that ends `short_ms` early.
    fn told_about_a_file_that_ends(short_ms: Option<u64>) -> (SourceIsoEarlyEnd, Vec<String>) {
        let state = test_state();
        session_row(&state, "take", "Take", Path::new("take.mkv"));
        let mut events = state.events.subscribe();
        let end = Instant::now();
        let stop = short_ms.map(|short| end + Duration::from_millis(short));
        let early = report_early_end(&state, "take", "Camera", 124, 30, end, stop, stop.is_none());
        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            told.push(format!("{event:?}"));
        }
        (early, told)
    }

    #[test]
    fn a_file_half_a_second_short_of_stop_is_logged_and_nobody_is_worried() {
        for short_ms in [1, 33, 500] {
            let (early, told) = told_about_a_file_that_ends(Some(short_ms));
            assert_eq!(early, SourceIsoEarlyEnd::JustBeforeStop);
            assert_eq!(told, Vec::<String>::new());
        }
        // The Library's "Ended early" line reads this word.
        assert_ne!(SourceIsoEarlyEnd::JustBeforeStop.outcome(), "shed");
    }

    #[test]
    fn a_file_more_than_half_a_second_short_says_where_it_ends() {
        // While the take records nobody knows how much will be missing.
        for short_ms in [Some(501), Some(2_000), None] {
            let (early, told) = told_about_a_file_that_ends(short_ms);
            assert_eq!(early, SourceIsoEarlyEnd::Shed);
            assert_eq!(told.len(), 1, "one notice: {told:?}");
            assert!(told[0].contains("The Camera file ends at 0:04."));
        }
    }

    #[test]
    fn a_file_that_kept_less_than_its_end_is_as_long_as_its_pictures() {
        let epoch = Instant::now();
        let stop = epoch + Duration::from_millis(4_137);
        // One picture of 125 missing at 30 fps.
        assert_eq!(
            source_iso_short_end(Some(120), 30, epoch, stop),
            Some((120, Duration::from_secs(4)))
        );
        assert!(source_iso_short_end(Some(124), 30, epoch, stop).is_some());
        // It reached its end, also when that end is its own last picture.
        assert_eq!(source_iso_short_end(Some(125), 30, epoch, stop), None);
        let at_120 = epoch + Duration::from_secs(4);
        assert_eq!(source_iso_short_end(Some(120), 30, epoch, at_120), None);
        // It recorded to the end, or it has no picture.
        assert_eq!(source_iso_short_end(None, 30, epoch, stop), None);
        assert_eq!(source_iso_short_end(Some(0), 30, epoch, stop), None);
    }

    /// A muxer that dies closes the sound pipe too. Its exit code still fails
    /// the file, also when it had all the sound the file needs.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_muxer_that_dies_fails_its_file_whatever_the_sound_tap_says() {
        let mut child = fixture_child().await;
        child.start_kill().unwrap();
        let killed = child.wait().await.unwrap();
        assert!(muxer_exit_failure("Camera", killed).is_some());
        let mut child = fixture_child().await;
        drop(child.stdin.take());
        let ended = child.wait().await.unwrap();
        assert_eq!(muxer_exit_failure("Camera", ended), None);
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
                file: RecordingRole::Screen.into(),
                subject: "Screen".into(),
                name: "Screen".into(),
                own_camera: None,
                mkv_path: PathBuf::from("/nonexistent-iso-owned-file"),
                intended_mkv_path: PathBuf::from("/nonexistent-iso-public-file"),
                video_fifo: crate::fifo::transport_path(&format!(
                    "absent-{}",
                    uuid::Uuid::new_v4()
                )),
                video_fifo_owned: false,
                audio_fifo: None,
                bridge: Some(bridge),
                #[cfg(target_os = "linux")]
                linux: None,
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
            #[cfg(target_os = "linux")]
            left_out: Vec::new(),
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

    /// The Library's row for one file. A health event needs its take's row.
    fn session_row(state: &AppState, id: &str, title: &str, file: &Path) {
        let params = base_params();
        state
            .database
            .create_session(&crate::storage::NewSession {
                id: id.into(),
                title: title.into(),
                started_at: chrono::Utc::now().to_rfc3339(),
                mode: "record".into(),
                output_path: Some(file.display().to_string()),
                container: Some("mkv".into()),
                stream_preset: None,
                sources: params.sources,
                layout: params.layout,
                output: params.output,
            })
            .unwrap();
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

    async fn state_with_cameras(numbers: &[usize]) -> AppState {
        let state = test_state();
        crate::camera_pool::CameraPool::test_run_fixtures(&state, numbers).await;
        state
    }

    fn params_with(screen: Option<&str>, camera: usize, others: &[usize]) -> StartSessionParams {
        let mut params = base_params();
        params.sources.screen_id = screen.map(ToString::to_string);
        params.sources.camera_id = Some(crate::camera_fixture::numbered_fixture_device_id(camera));
        params.sources.cameras = others
            .iter()
            .map(|&number| crate::camera_fixture::numbered_fixture_device_id(number))
            .collect();
        params
    }

    /// Plan 279 M7: a file for the main camera, then the scene's other ones,
    /// then the ones standing by; one that delivers nothing has none.
    #[tokio::test]
    async fn every_camera_that_delivers_gets_its_file_once() {
        let state = state_with_cameras(&[1, 2, 3, 4]).await;
        let plan = armed_plan(&state, &params_with(Some("screen:1"), 3, &[2, 9]))
            .await
            .unwrap()
            .unwrap();
        let ids: Vec<_> = plan
            .cameras
            .iter()
            .map(|camera| camera.id.clone())
            .collect();
        assert_eq!(
            ids,
            [3, 2, 1, 4].map(crate::camera_fixture::numbered_fixture_device_id)
        );
        assert_eq!(plan.cameras[1].format, Some((320, 180)));
        let slugs: Vec<_> = plan.files().map(SourceIsoFile::slug).collect();
        assert_eq!(
            slugs,
            ["screen", "camera", "camera-2", "camera-3", "camera-4"]
        );
    }

    #[tokio::test]
    async fn two_cameras_need_no_screen_and_one_still_does() {
        let state = state_with_cameras(&[1]).await;
        let refusal = armed_plan(&state, &params_with(None, 1, &[2]))
            .await
            .expect_err("camera 2 delivers nothing")
            .to_string();
        assert!(refusal.contains(REFUSAL_MISSING_SCREEN), "{refusal}");
        let state = state_with_cameras(&[1, 2]).await;
        for others in [&[2][..], &[]] {
            let plan = armed_plan(&state, &params_with(None, 1, others))
                .await
                .unwrap()
                .unwrap();
            assert!(!plan.screen);
            assert_eq!(plan.cameras.len(), 2);
        }
    }

    #[test]
    fn a_file_is_named_by_its_camera_only_beside_another_camera() {
        let one = SourceIsoPlan::of_cameras(true, &["Desk"]);
        let camera = SourceIsoFile::camera(0);
        assert_eq!(one.label(camera), None);
        assert_eq!(one.subject(camera), "Camera");
        assert_eq!(one.file_name(camera), "Camera");
        let mut two = SourceIsoPlan::of_cameras(true, &["Desk", "Overhead"]);
        two.cameras[1].name = None;
        assert_eq!(two.label(RecordingRole::Screen.into()), None);
        assert_eq!(two.subject(camera), "Camera (Desk)");
        assert_eq!(two.file_name(camera), "Desk");
        assert_eq!(two.file_name(RecordingRole::Screen.into()), "Screen");
        assert_eq!(two.subject(SourceIsoFile::camera(1)), "Camera (Camera 2)");
        let twins = SourceIsoPlan::of_cameras(false, &["Webcam", "Desk", "Webcam"]);
        let names = twins.files().map(|file| twins.label(file).unwrap());
        assert_eq!(names.collect::<Vec<_>>(), ["Webcam", "Desk", "Webcam 2"]);
        // The first camera's file and row are the ones a one-camera take has.
        let combined = Path::new("/takes/show.mkv");
        let paths = two
            .files()
            .map(|file| recording_role_mkv_path(combined, file));
        assert_eq!(
            paths.collect::<Vec<_>>(),
            ["show-screen.mkv", "show-camera.mkv", "show-camera-2.mkv"]
                .map(|name| Path::new("/takes").join(name))
        );
        for file in two.files() {
            assert_eq!(
                SourceIsoFile::take_of(&file.session_id("take")),
                Some("take")
            );
        }
        assert_eq!(SourceIsoFile::take_of("take"), None);
        assert_eq!(SourceIsoFile::take_of("-camera-2"), None);
    }

    /// Only the streamer's own removal ends a further camera's file.
    #[tokio::test]
    async fn a_camera_taken_off_the_ready_list_ends_its_file() {
        let state = state_with_cameras(&[1, 2]).await;
        let second = crate::camera_fixture::numbered_fixture_device_id(2);
        let mut watch = OnReadyList::default();
        assert!(!watch.left(&state, &second).await);
        crate::camera_pool::CameraPool::test_run_fixtures(&state, &[1]).await;
        assert!(watch.left(&state, &second).await);
        // One that a scene brought along was never on the list.
        assert!(!OnReadyList::default().left(&state, &second).await);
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
            cfg!(any(
                target_os = "macos",
                target_os = "windows",
                target_os = "linux"
            ))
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

    /// W427: plain-English post-take notice for one or several separate files
    /// missing sound, adding the main recording sentence only when confirmed.
    #[test]
    fn separate_files_sound_incomplete_message_matches_approved_copy() {
        use crate::source_audio_tap::SoundShortfall;

        assert_eq!(separate_files_sound_incomplete_message(&[], true), None);

        let no_sound = [SeparateFileSoundReport {
            file_name: "Screen".into(),
            shortfall: SoundShortfall::NoSound,
        }];
        assert_eq!(
            separate_files_sound_incomplete_message(&no_sound, true).as_deref(),
            Some(
                "Screen file has no sound. Its sound wasn't ready in time when you stopped. The main recording is complete."
            )
        );
        assert_eq!(
            separate_files_sound_incomplete_message(&no_sound, false).as_deref(),
            Some("Screen file has no sound. Its sound wasn't ready in time when you stopped.")
        );

        let missing_end = [SeparateFileSoundReport {
            file_name: "Camera".into(),
            shortfall: SoundShortfall::MissingEnd,
        }];
        assert_eq!(
            separate_files_sound_incomplete_message(&missing_end, true).as_deref(),
            Some(
                "Camera file is missing sound at the end. The last part of its sound wasn't ready in time when you stopped. The main recording is complete."
            )
        );
        assert_eq!(
            separate_files_sound_incomplete_message(&missing_end, false).as_deref(),
            Some(
                "Camera file is missing sound at the end. The last part of its sound wasn't ready in time when you stopped."
            )
        );

        // Multiple affected files collapse into one notice.
        let both_no_sound = [
            SeparateFileSoundReport {
                file_name: "Screen".into(),
                shortfall: SoundShortfall::NoSound,
            },
            SeparateFileSoundReport {
                file_name: "Camera".into(),
                shortfall: SoundShortfall::NoSound,
            },
        ];
        assert_eq!(
            separate_files_sound_incomplete_message(&both_no_sound, true).as_deref(),
            Some(
                "Screen and Camera files have no sound. Their sound wasn't ready in time when you stopped. The main recording is complete."
            )
        );

        let both_missing_end = [
            SeparateFileSoundReport {
                file_name: "Screen".into(),
                shortfall: SoundShortfall::MissingEnd,
            },
            SeparateFileSoundReport {
                file_name: "Desk".into(),
                shortfall: SoundShortfall::MissingEnd,
            },
        ];
        assert_eq!(
            separate_files_sound_incomplete_message(&both_missing_end, false).as_deref(),
            Some(
                "Screen and Desk files are missing sound at the end. The last part of their sound wasn't ready in time when you stopped."
            )
        );

        let mixed = [
            SeparateFileSoundReport {
                file_name: "Screen".into(),
                shortfall: SoundShortfall::NoSound,
            },
            SeparateFileSoundReport {
                file_name: "Camera".into(),
                shortfall: SoundShortfall::MissingEnd,
            },
        ];
        assert_eq!(
            separate_files_sound_incomplete_message(&mixed, true).as_deref(),
            Some(
                "Screen and Camera files are missing sound. Their sound wasn't ready in time when you stopped. The main recording is complete."
            )
        );
    }
}

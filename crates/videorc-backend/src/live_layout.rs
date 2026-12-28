//! Live layout preset switching on the native compositor path — Studio Shell And
//! Live Control Plan, slice D1.
//!
//! The compositor already swaps scene snapshots atomically per frame
//! ([`update_compositor_scene`] is revision-ordered and never touches the encoders),
//! so a preset change while recording/streaming is a scene-snapshot swap, not a
//! pipeline restart. What this module adds:
//!
//! - **Hot path:** every source the target preset needs is already delivering fresh
//!   frames → commit the new scene immediately.
//! - **Warm path (swap-on-ready, decision 6):** a needed source is not live → start
//!   it, keep the OLD layout on program output until the source delivers its first
//!   fresh frames, then commit atomically. Viewers never see a placeholder; the
//!   pending state lives in the UI only.
//! - **Honest blocking:** a preset that needs an unselected device, or a source that
//!   fails to start in time, returns an exact error and leaves the running layout
//!   untouched (no silent partial state).
//! - **Revision discipline:** committed revisions are always above both the current
//!   compositor revision and the wallclock-millis revisions used at session start, so
//!   live commits can never be silently rejected by the stale-revision guard.

use std::time::Duration;

use anyhow::{Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use crate::compositor::update_compositor_scene;
use crate::linux_portal_capture::parse_portal_source_id;
use crate::live_scene::{ApplyMode, MutationContext, MutationKind, classify_mutation};
#[cfg(test)]
use crate::preview_camera::preview_camera_status_and_starting_identity;
use crate::preview_camera::{
    PreviewCameraFrameInfo, PreviewCameraStartingIdentity,
    begin_capture_recovery_explicit_camera_configuration_mutation, begin_preview_camera_stop,
    begin_preview_camera_stop_if_starting, camera_capture_geometry_is_stale,
    finish_preview_camera_stop, preview_camera_latest_frame_info, preview_camera_status,
    reconcile_explicit_camera_configuration_change, start_preview_camera_for_layout,
    start_preview_camera_for_layout_until_transition_complete,
};
use crate::preview_screen::{
    PreviewScreenFrameInfo, PreviewScreenStartingIdentity, preview_screen_latest_frame_info,
};
use crate::preview_screen::{
    acquire_preview_screen_transition, begin_preview_screen_stop_if_starting_with_transition,
    begin_preview_screen_stop_with_transition, finish_preview_screen_stop, preview_screen_status,
    start_preview_screen_for_live_switch,
};
use crate::protocol::default_layout_settings;
use crate::protocol::{
    CompositorSceneUpdateParams, CompositorStatus, LayoutPreset, LayoutSettings,
    PreviewCameraStartParams, PreviewCameraState, PreviewCameraStatus, PreviewScreenStartParams,
    PreviewScreenState, PreviewScreenStatus, Scene, SceneCommitStatus, SceneConfigParams,
    SceneLayoutApplyParams, SceneSourceKind, SourceSelection, VideoSettings,
};
use crate::scene::{scene_from_capture_config, validate_scene_background};
use crate::screen_capture::{
    is_windows_gdigrab_desktop_screen_id, is_windows_monitor_screen_id,
    parse_screencapturekit_display_id, parse_screencapturekit_window_id,
};
use crate::state::AppState;

/// Camera warm-start budget covers teardown + AVCaptureSession config +
/// startRunning() + the FIRST FRESH FRAME. External capture devices (Cam Link,
/// Continuity Camera, virtual cams) can take well over 5s to deliver a first
/// frame after HDMI renegotiation, so the camera gets the same budget as the
/// screen. A retry within `preview_camera::CAMERA_FIRST_FRAME_REUSE_GRACE`
/// joins the in-flight warm-up instead of restarting the device.
const WARM_CAMERA_START_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the scene must sit still before an idle geometry resync may
/// restart the camera. Long enough that scene browsing (and any 320ms scene
/// glide) never cycles the device; short enough that the capture box catches
/// up soon after the user settles on a layout.
const CAMERA_GEOMETRY_RESYNC_SETTLE: Duration = Duration::from_secs(2);
const WARM_SCREEN_START_TIMEOUT: Duration = Duration::from_secs(15);
const WARM_SOURCE_POLL: Duration = Duration::from_millis(100);
const LAYOUT_INTENT_CANCEL_POLL: Duration = Duration::from_millis(25);
const UNUSED_CAMERA_STOP_GRACE: Duration = Duration::from_secs(1);
/// A source counts as live only when its newest frame is at most this old — a stalled
/// capturer must not be swapped onto program output.
const SOURCE_FRESH_FRAME_MAX_AGE_MS: u64 = 1_500;

#[derive(Debug, Clone)]
struct SourceReadinessDeadlines {
    camera: Option<Instant>,
    screen: Option<Instant>,
    camera_admission: Option<PreviewCameraStartingIdentity>,
    screen_admission: Option<PreviewScreenStartingIdentity>,
}

#[derive(Debug, Clone, Default)]
struct SourceStartAdmission {
    camera: Option<PreviewCameraStartingIdentity>,
    screen: Option<PreviewScreenStartingIdentity>,
}

#[derive(Debug, Clone)]
struct SourceReadinessGuard {
    source_label: &'static str,
    deadline: Instant,
    target_sources: SourceSelection,
    admission: SourceStartAdmission,
}

impl SourceReadinessDeadlines {
    fn starting_now(needs: SceneSourceNeeds) -> Self {
        let now = Instant::now();
        Self {
            camera: needs
                .camera
                .then(|| now + warm_source_start_timeout("camera")),
            screen: needs
                .screen
                .then(|| now + warm_source_start_timeout("screen")),
            camera_admission: None,
            screen_admission: None,
        }
    }
}

fn warm_source_start_timeout(source_label: &str) -> Duration {
    match source_label {
        "screen" => WARM_SCREEN_START_TIMEOUT,
        _ => WARM_CAMERA_START_TIMEOUT,
    }
}

fn fallback_video_settings() -> crate::protocol::VideoSettings {
    crate::protocol::VideoSettings {
        preset: crate::protocol::VideoPreset::Tutorial1440p30,
        width: 2560,
        height: 1440,
        fps: 30,
        bitrate_kbps: 8000,
    }
}

/// Which real sources the target scene composes (visible sources only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SceneSourceNeeds {
    pub camera: bool,
    pub screen: bool,
}

/// What a layout transaction asks of the screen beyond what its program
/// scene composes (plan 231 D18 and D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ScreenDemand {
    /// Retirement only: keep an existing screen capture; never start it.
    retain: bool,
    /// The running vertical leg draws the selected screen: it is needed.
    vertical_leg: bool,
}

/// The sources a program transaction needs: what its scene composes, plus
/// the selected screen while the running vertical leg draws it (plan 231
/// D4). Without a selected screen the leg has nothing to ask for.
fn transaction_source_needs(
    scene: &Scene,
    sources: &SourceSelection,
    demand: ScreenDemand,
) -> SceneSourceNeeds {
    let needs = required_scene_sources(scene);
    SceneSourceNeeds {
        screen: needs.screen
            || (demand.vertical_leg
                && (sources.screen_id.is_some() || sources.window_id.is_some())),
        ..needs
    }
}

/// Plan 231 D18 (review fix): a camera change keeps the screen demand of the
/// scene on stream. A scene that shows no screen keeps its screen capture
/// running (`retain`), and swapping the camera must not retire it. Only while
/// the capture selection is the one that demand was made for.
async fn camera_change_keeps_screen(state: &AppState, sources: &SourceSelection) -> bool {
    let intents = state.layout_intents.lock().await;
    intents.latest_needs_screen
        && intents.latest_sources.as_ref().is_some_and(|previous| {
            previous.screen_id == sources.screen_id
                && previous.window_id == sources.window_id
                && previous.camera_id != sources.camera_id
        })
}

/// Which real sources are currently delivering fresh frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceLiveness {
    pub camera: bool,
    pub screen: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveLayoutApplyStatus {
    pub applied: bool,
    /// "idle" (no active session), "hot", or "warm".
    pub mode: String,
    pub scene_revision: u64,
    pub scene: Scene,
    pub intent_id: u64,
    pub compositor_status: CompositorStatus,
    pub presentation_proven: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A switch that adds a source gave up waiting for its first frame (plan 216
/// A3). `ServerResponse::error` carries a code and a message, nothing else, so
/// the source kind rides in the code and the toast can name it.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct LayoutSourceNotReady {
    /// "camera" or "screen".
    pub kind: &'static str,
    pub message: String,
}

pub const LAYOUT_CAMERA_NOT_READY_CODE: &str = "layout-camera-not-ready";
pub const LAYOUT_SCREEN_NOT_READY_CODE: &str = "layout-screen-not-ready";

impl LayoutSourceNotReady {
    pub fn code(&self) -> &'static str {
        match self.kind {
            "screen" => LAYOUT_SCREEN_NOT_READY_CODE,
            _ => LAYOUT_CAMERA_NOT_READY_CODE,
        }
    }
}

/// A preset that needs a source the selection does not have: the screen set
/// to None, or the camera Off. Unlike a source that is slow to start, trying
/// again cannot help, so the code names the missing source and the toast can
/// send the streamer to Sources instead of "try again".
#[derive(Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct LayoutSourceNotSelected {
    /// "camera" or "screen".
    pub kind: &'static str,
    pub message: String,
}

pub const LAYOUT_CAMERA_NOT_SELECTED_CODE: &str = "layout-camera-not-selected";
pub const LAYOUT_SCREEN_NOT_SELECTED_CODE: &str = "layout-screen-not-selected";

impl LayoutSourceNotSelected {
    pub fn code(&self) -> &'static str {
        match self.kind {
            "screen" => LAYOUT_SCREEN_NOT_SELECTED_CODE,
            _ => LAYOUT_CAMERA_NOT_SELECTED_CODE,
        }
    }
}

/// An idle scene reload that found a session already in the slot: a
/// recording, a Clips ring, or a performance check's hidden session. Nothing
/// failed; the session carries its own scene and the renderer reloads once the
/// slot is free. Its own code keeps it out of "Videorc hit a problem" (a 0.36.0
/// tester saw that toast as first-run setup's performance check started).
#[derive(Debug, PartialEq, thiserror::Error)]
#[error("Idle capture-config scene reload was superseded by session startup")]
pub struct IdleSceneReloadSuperseded;

pub const SCENE_RELOAD_SUPERSEDED_CODE: &str = "scene-reload-superseded";

/// The response code for a failed idle scene reload: the superseded refusal
/// has its own, anything else keeps the route's own code.
pub fn idle_scene_reload_failure_code(
    error: &anyhow::Error,
    fallback: &'static str,
) -> &'static str {
    if error.downcast_ref::<IdleSceneReloadSuperseded>().is_some() {
        SCENE_RELOAD_SUPERSEDED_CODE
    } else {
        fallback
    }
}

/// The response code for a failed layout apply: a typed refusal names its
/// source kind, anything else keeps the route's own code.
pub fn layout_failure_code(error: &anyhow::Error, fallback: &'static str) -> &'static str {
    if let Some(not_ready) = error.downcast_ref::<LayoutSourceNotReady>() {
        return not_ready.code();
    }
    if error
        .downcast_ref::<crate::recording::SceneChangeRefused>()
        .is_some()
    {
        return crate::recording::SCENE_CHANGE_REFUSED_CODE;
    }
    error
        .downcast_ref::<LayoutSourceNotSelected>()
        .map(LayoutSourceNotSelected::code)
        .unwrap_or(fallback)
}

/// The scene's other cameras (plan 279 M5) are no need of its: it shows the
/// ones that run and starts none.
pub fn required_scene_sources(scene: &Scene) -> SceneSourceNeeds {
    let mut needs = SceneSourceNeeds::default();
    for source in scene.sources.iter().filter(|source| {
        source.visible
            && source.device_id.is_some()
            && !videorc_protocol::cameras::is_other_camera_source_id(&source.id)
    }) {
        match source.kind {
            SceneSourceKind::Camera => needs.camera = true,
            SceneSourceKind::Screen | SceneSourceKind::Window => needs.screen = true,
            SceneSourceKind::TestPattern => {}
        }
    }
    needs
}

pub fn missing_sources(needs: SceneSourceNeeds, live: SourceLiveness) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if needs.screen && !live.screen {
        missing.push("screen");
    }
    if needs.camera && !live.camera {
        missing.push("camera");
    }
    missing
}

/// The target scene's sources the installed program scene already composes:
/// visible, the same kind family (camera, or screen/window) and the same
/// device id (plan 216 A2).
fn already_composed_sources(installed: Option<&Scene>, target: &Scene) -> SceneSourceNeeds {
    let Some(installed) = installed else {
        return SceneSourceNeeds::default();
    };
    let composes = |screen_family: bool, device_id: &str| {
        installed.sources.iter().any(|source| {
            source.visible
                && source.device_id.as_deref() == Some(device_id)
                && match source.kind {
                    SceneSourceKind::Camera => !screen_family,
                    SceneSourceKind::Screen | SceneSourceKind::Window => screen_family,
                    SceneSourceKind::TestPattern => false,
                }
        })
    };
    let mut composed = SceneSourceNeeds::default();
    for source in target.sources.iter().filter(|source| {
        source.visible && !videorc_protocol::cameras::is_other_camera_source_id(&source.id)
    }) {
        let Some(device_id) = source.device_id.as_deref() else {
            continue;
        };
        match source.kind {
            SceneSourceKind::Camera => composed.camera |= composes(false, device_id),
            SceneSourceKind::Screen | SceneSourceKind::Window => {
                composed.screen |= composes(true, device_id)
            }
            SceneSourceKind::TestPattern => {}
        }
    }
    composed
}

/// The composed sources whose capture runs now (starting or live, frames or
/// not). A composed source that is stopped, failed or missing is started and
/// waited for as before: a rearrangement may be the only thing that starts
/// it, and the recovery driver only restarts a capture that runs.
fn composed_and_running(
    composed: SceneSourceNeeds,
    camera: &PreviewCameraStatus,
    screen: &PreviewScreenStatus,
) -> SceneSourceNeeds {
    SceneSourceNeeds {
        camera: composed.camera
            && matches!(
                camera.state,
                PreviewCameraState::Starting | PreviewCameraState::Live
            ),
        screen: composed.screen
            && matches!(
                screen.state,
                PreviewScreenState::Starting | PreviewScreenState::Live
            ),
    }
}

/// What a transaction must see a fresh frame from before it commits: `needs`
/// minus what the program already composes and captures (plan 216 D1). A source the
/// change ADDS waits for its first frame as always; one the program already
/// shows is the recovery driver's problem when it stalls, so a rearrangement
/// of the same sources (Freeform, a preset that keeps them, Fit/Fill) commits
/// now instead of failing after its 15 s budget.
fn readiness_needs(
    needs: SceneSourceNeeds,
    already_composed: SceneSourceNeeds,
) -> SceneSourceNeeds {
    SceneSourceNeeds {
        camera: needs.camera && !already_composed.camera,
        screen: needs.screen && !already_composed.screen,
    }
}

/// Classify the swap through the LS1 model: hot when every needed source is live,
/// warm otherwise (start, then swap on ready).
pub fn plan_live_swap(
    mutation_kind: MutationKind,
    needs: SceneSourceNeeds,
    live: SourceLiveness,
) -> ApplyMode {
    let required_sources_active = missing_sources(needs, live).is_empty();
    classify_mutation(
        mutation_kind,
        &MutationContext {
            required_sources_active,
        },
    )
}

/// Live commits must beat both the current compositor revision and the
/// wallclock-millis revisions stamped at session start; otherwise the compositor's
/// stale-revision guard would silently drop them (the pre-D1 bug: renderer counters
/// started at 0 and every mid-session scene push was rejected).
pub fn next_scene_revision(current: Option<u64>, now_millis: u64) -> u64 {
    current
        .map(|revision| revision.saturating_add(1))
        .unwrap_or(0)
        .max(now_millis)
}

#[cfg(test)]
pub fn camera_status_is_live(status: &PreviewCameraStatus) -> bool {
    status.state == PreviewCameraState::Live && fresh_frame_age(status.frame_age_ms)
}

#[cfg(test)]
pub fn screen_status_is_live(status: &PreviewScreenStatus) -> bool {
    status.state == PreviewScreenState::Live && screen_has_frame_evidence(status, None)
}

fn fresh_frame_age(frame_age_ms: Option<u64>) -> bool {
    frame_age_ms.is_some_and(|age| age <= SOURCE_FRESH_FRAME_MAX_AGE_MS)
}

fn camera_frame_info_is_live(frame_info: Option<PreviewCameraFrameInfo>) -> bool {
    frame_info.is_some_and(|frame| frame.frame_age_ms <= SOURCE_FRESH_FRAME_MAX_AGE_MS)
}

fn screen_has_frame_evidence(
    status: &PreviewScreenStatus,
    frame_info: Option<PreviewScreenFrameInfo>,
) -> bool {
    frame_info.is_some() || status.sequence.is_some() || status.frames_captured > 0
}

#[cfg(test)]
fn target_camera_status_is_live(
    status: &PreviewCameraStatus,
    target_sources: Option<&SourceSelection>,
) -> bool {
    target_camera_is_live(status, None, target_sources)
}

fn target_camera_is_live(
    status: &PreviewCameraStatus,
    frame_info: Option<PreviewCameraFrameInfo>,
    target_sources: Option<&SourceSelection>,
) -> bool {
    if status.state != PreviewCameraState::Live
        || !(fresh_frame_age(status.frame_age_ms) || camera_frame_info_is_live(frame_info))
    {
        return false;
    }
    match target_sources.and_then(|sources| sources.camera_id.as_deref()) {
        Some(camera_id) => status.camera_id.as_deref() == Some(camera_id),
        None => true,
    }
}

fn selected_screen_source_id(sources: &SourceSelection) -> Option<&str> {
    sources
        .window_id
        .as_deref()
        .or(sources.screen_id.as_deref())
}

#[cfg(test)]
fn target_screen_status_is_live(
    status: &PreviewScreenStatus,
    target_sources: Option<&SourceSelection>,
) -> bool {
    target_screen_is_live(status, None, target_sources)
}

fn target_screen_is_live(
    status: &PreviewScreenStatus,
    frame_info: Option<PreviewScreenFrameInfo>,
    target_sources: Option<&SourceSelection>,
) -> bool {
    if status.state != PreviewScreenState::Live || !screen_has_frame_evidence(status, frame_info) {
        return false;
    }
    match target_sources.and_then(selected_screen_source_id) {
        Some(source_id) => status.source_id.as_deref() == Some(source_id),
        None => true,
    }
}

/// A preset that composes a device which is not even selected can never swap; report
/// exactly what is missing instead of degrading silently.
pub fn preset_selection_blocker(params: &SceneConfigParams) -> Option<LayoutSourceNotSelected> {
    let preset = &params.layout.layout_preset;
    // The inset scenes (ScreenCamera + its vertical twin) tolerate a missing
    // camera — the screen still fills the frame; the banded arrangements
    // would show a dead band, so the camera is required there.
    let needs_camera = matches!(
        preset,
        LayoutPreset::CameraOnly
            | LayoutPreset::DualSplit
            | LayoutPreset::CameraPip
            | LayoutPreset::VerticalDualSplit
            | LayoutPreset::VerticalCameraPip
            | LayoutPreset::SideBySide
            | LayoutPreset::VerticalCameraTop
            | LayoutPreset::VerticalCameraBottom
            | LayoutPreset::VerticalSplit
    );
    let needs_screen = matches!(
        preset,
        LayoutPreset::ScreenOnly
            | LayoutPreset::ScreenCamera
            | LayoutPreset::SideBySide
            | LayoutPreset::VerticalCameraTop
            | LayoutPreset::VerticalCameraBottom
            | LayoutPreset::VerticalSplit
            | LayoutPreset::VerticalScreenCamera
            | LayoutPreset::VerticalScreenOnly
    );
    let camera_selected = params.sources.camera_id.is_some();
    let screen_selected = params.sources.test_pattern
        || screen_source_can_feed_compositor(params.sources.screen_id.as_deref())
        || window_source_can_feed_compositor(params.sources.window_id.as_deref());
    if needs_camera && !camera_selected {
        return Some(LayoutSourceNotSelected {
            kind: "camera",
            message: format!(
                "Layout preset {preset:?} needs a camera, but no camera is selected. Pick a camera, then switch."
            ),
        });
    }
    if needs_screen && !screen_selected {
        let message = if params.sources.screen_id.is_some() || params.sources.window_id.is_some() {
            format!(
                "Layout preset {preset:?} needs a native screen or window source, but the selected source cannot feed the native compositor. Pick a screen or window again, then switch."
            )
        } else {
            format!(
                "Layout preset {preset:?} needs a screen or window, but none is selected. Pick one, then switch."
            )
        };
        return Some(LayoutSourceNotSelected {
            kind: "screen",
            message,
        });
    }
    None
}

/// Whether this screen id can feed the live compositor: native GPU-backed
/// capture on macOS/Windows, or a Linux desktop-portal source on the CPU/BMP
/// proof path. Portal ids are not native-surface sources.
fn screen_source_can_feed_compositor(screen_id: Option<&str>) -> bool {
    screen_source_is_native(screen_id) || source_id_is_portal(screen_id)
}

fn window_source_can_feed_compositor(window_id: Option<&str>) -> bool {
    window_source_is_native(window_id) || source_id_is_portal(window_id)
}

fn source_id_is_portal(source_id: Option<&str>) -> bool {
    source_id.is_some_and(|id| parse_portal_source_id(id).is_some())
}

fn screen_source_is_native(screen_id: Option<&str>) -> bool {
    let Some(screen_id) = screen_id else {
        return false;
    };
    if parse_screencapturekit_display_id(screen_id).is_some() {
        return true;
    }
    if is_windows_monitor_screen_id(screen_id) {
        return true;
    }
    is_windows_gdigrab_desktop_screen_id(screen_id)
}

fn window_source_is_native(window_id: Option<&str>) -> bool {
    let Some(window_id) = window_id else {
        return false;
    };
    parse_screencapturekit_window_id(window_id).is_some()
}

async fn source_liveness(state: &AppState, target_sources: &SourceSelection) -> SourceLiveness {
    source_readiness(state, target_sources).await.live
}

#[derive(Debug, Clone)]
struct SourceReadiness {
    live: SourceLiveness,
    camera_status: PreviewCameraStatus,
    screen_status: PreviewScreenStatus,
    camera_frame: Option<PreviewCameraFrameInfo>,
    screen_frame: Option<PreviewScreenFrameInfo>,
}

async fn source_readiness(state: &AppState, target_sources: &SourceSelection) -> SourceReadiness {
    let camera = preview_camera_status(state).await;
    let screen = preview_screen_status(state).await;
    let camera_frame = preview_camera_latest_frame_info(state).await;
    let screen_frame = preview_screen_latest_frame_info(state).await;
    let live = SourceLiveness {
        camera: target_camera_is_live(&camera, camera_frame, Some(target_sources)),
        screen: target_screen_is_live(&screen, screen_frame, Some(target_sources)),
    };
    SourceReadiness {
        live,
        camera_status: camera,
        screen_status: screen,
        camera_frame,
        screen_frame,
    }
}

/// Apply a layout preset (or full layout change) to the active program scene.
/// Legacy callers may omit an intent id; the backend allocates one while preserving
/// the same readiness and commit semantics used by idle preview.
pub async fn apply_layout_live(
    state: &AppState,
    request: SceneLayoutApplyParams,
) -> Result<LiveLayoutApplyStatus> {
    if request.simulcast_leg {
        return apply_simulcast_leg_request(state, request.config, request.intent_id).await;
    }
    apply_scene_transaction(
        state,
        request.config,
        MutationKind::LayoutSetPreset,
        None,
        "layout switch",
        request.intent_id,
        ScreenDemand {
            retain: request.retain_screen == Some(true),
            vertical_leg: request.vertical_leg_screen == Some(true),
        },
    )
    .await
}

/// Idle preview uses the same source readiness and atomic commit path as an active
/// recording/stream. The separate route makes ownership explicit at the renderer
/// boundary without introducing a second scene writer.
pub async fn apply_layout_preview(
    state: &AppState,
    request: SceneLayoutApplyParams,
) -> Result<LiveLayoutApplyStatus> {
    apply_scene_transaction(
        state,
        request.config,
        MutationKind::LayoutSetPreset,
        None,
        "preview layout switch",
        request.intent_id,
        // Off air there is no vertical leg to draw a screen.
        ScreenDemand {
            retain: request.retain_screen == Some(true),
            vertical_leg: false,
        },
    )
    .await
}

/// Switch a selected source device during an active session. The target scene keeps
/// the current layout/video, but liveness is evaluated against the newly selected
/// device id so the old camera/screen cannot masquerade as ready.
pub async fn apply_source_device_switch_live(
    state: &AppState,
    params: SceneConfigParams,
) -> Result<LiveLayoutApplyStatus> {
    let session_id = state
        .recording
        .lock()
        .await
        .as_ref()
        .map(|active| active.session_id.clone());
    if let Some(session_id) = session_id {
        let current = crate::live_source_switch::get(state, &session_id)
            .await
            .map_err(|error| anyhow::anyhow!(error.message()))?;
        if params.sources.microphone_id != current.confirmed.microphone_id {
            bail!("Use session.source.switch for microphone replacement.");
        }
        let camera_changed = params.sources.camera_id != current.confirmed.camera_id;
        let capture_changed = params.sources.screen_id != current.confirmed.screen_id
            || params.sources.window_id != current.confirmed.window_id;
        if camera_changed && capture_changed {
            bail!("Change one live source at a time.");
        }
        let kind = if camera_changed {
            crate::live_source_switch::SourceKind::Camera
        } else {
            crate::live_source_switch::SourceKind::Capture
        };
        let device_id = if camera_changed {
            params.sources.camera_id
        } else {
            params.sources.window_id.or(params.sources.screen_id)
        };
        // This layout was made for the picked camera.
        let camera = camera_changed.then_some(crate::live_source_switch::PickedCamera {
            background: params.layout.camera_background,
        });
        let result = crate::live_source_switch::switch(
            state,
            crate::live_source_switch::SourceSwitchParams {
                session_id,
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_source_revision: current.source_revision,
                kind,
                device_id,
                protected_overlay_window_ids: params.protected_overlay_window_ids,
                camera,
            },
        )
        .await
        .map_err(|error| anyhow::anyhow!(error.message()))?;
        let operation = result
            .last_operation
            .ok_or_else(|| anyhow::anyhow!("Source change has no terminal receipt."))?;
        if operation.stage != crate::live_source_switch::SwitchStage::Applied {
            bail!(
                operation
                    .reason
                    .unwrap_or_else(|| "Source change was not applied.".into())
            );
        }
        let scene = state.scene.lock().await.clone();
        let status = state.compositor.lock().await.status.clone();
        return Ok(LiveLayoutApplyStatus {
            applied: true,
            mode: "hot".into(),
            scene_revision: status.scene_revision.unwrap_or(0),
            scene,
            intent_id: state.latest_layout_intent_id(),
            compositor_status: status,
            presentation_proven: operation.output_observed,
            message: None,
        });
    }
    let retain = camera_change_keeps_screen(state, &params.sources).await;
    apply_scene_transaction(
        state,
        params,
        MutationKind::SourceDeviceSwitch,
        None,
        "source device switch",
        None,
        ScreenDemand {
            retain,
            vertical_leg: false,
        },
    )
    .await
}

fn edit_source_selection(
    current: &SourceSelection,
    request: &crate::live_source_switch::SourceSwitchParams,
) -> SourceSelection {
    let mut sources = current.clone();
    match request.kind {
        crate::live_source_switch::SourceKind::Camera => {
            sources.camera_id = request.device_id.clone()
        }
        crate::live_source_switch::SourceKind::Capture => {
            sources.screen_id = request
                .device_id
                .clone()
                .filter(|id| id.starts_with("screen:"));
            sources.window_id = request
                .device_id
                .clone()
                .filter(|id| id.starts_with("window:"));
            sources.test_pattern = false;
        }
        crate::live_source_switch::SourceKind::Microphone => {}
    }
    sources
}

fn source_edit_needs(edit: &crate::compositor::CompositorSourceEdit) -> SceneSourceNeeds {
    edit.scenes()
        .fold(SceneSourceNeeds::default(), |needs, scene| {
            let scene_needs = required_scene_sources(scene);
            SceneSourceNeeds {
                camera: needs.camera || scene_needs.camera,
                screen: needs.screen || scene_needs.screen,
            }
        })
}

pub(crate) async fn switch_session_video_source(
    state: &AppState,
    request: &crate::live_source_switch::SourceSwitchParams,
) -> Result<()> {
    use crate::live_source_switch::{SourceKind, SwitchStage};
    if request.device_id.as_deref().is_some_and(|id| {
        id.is_empty()
            || match request.kind {
                SourceKind::Camera => !id.starts_with("camera:"),
                SourceKind::Capture => !id.starts_with("screen:") && !id.starts_with("window:"),
                SourceKind::Microphone => true,
            }
    }) {
        bail!("The selected source identity does not match its source kind.");
    }
    #[cfg(target_os = "windows")]
    if request.kind == SourceKind::Capture
        && request
            .device_id
            .as_deref()
            .is_some_and(|id| id.starts_with("window:"))
    {
        bail!(
            "Live Windows window capture is unavailable in the current capture adapter. Choose an available display; the current source is preserved."
        );
    }
    state
        .live_source_switch
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .validate_video_target(request)
        .map_err(anyhow::Error::msg)?;
    let original = state
        .compositor
        .lock()
        .await
        .source_edit_snapshot()
        .ok_or_else(|| anyhow::anyhow!("The running session has no editable compositor scene."))?;
    if request.kind == SourceKind::Capture
        && request.device_id.is_none()
        && source_edit_needs(&original).screen
    {
        bail!(
            "This layout requires a screen or window. Choose a replacement or change the layout first."
        );
    }
    let previous = state
        .live_source_switch
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .snapshot(&request.session_id)
        .map_err(|error| anyhow::anyhow!(error.message()))?
        .confirmed;
    let target_sources = edit_source_selection(&previous, request);
    let mut edit = original.clone();
    edit.patch(request.kind, request.device_id.as_deref(), &target_sources);
    let picked_camera = request
        .device_id
        .as_deref()
        .filter(|_| request.kind == SourceKind::Camera);
    if let Some(camera_id) = picked_camera {
        edit.dress(&state.cameras, camera_id);
    }
    let needs = source_edit_needs(&edit);
    let mut preparation_needs = needs;
    match request.kind {
        SourceKind::Camera => preparation_needs.camera |= request.device_id.is_some(),
        SourceKind::Capture => preparation_needs.screen |= request.device_id.is_some(),
        SourceKind::Microphone => unreachable!(),
    }
    let output = original.primary().outputs.iter().find(|output| {
        matches!(
            output.kind,
            crate::protocol::SceneOutputKind::Recording | crate::protocol::SceneOutputKind::Stream
        )
    });
    let video = output.map(|output| VideoSettings {
        width: output.width,
        height: output.height,
        fps: output.fps,
        ..fallback_video_settings()
    });
    let params = SceneConfigParams {
        sources: target_sources.clone(),
        layout: edit.layout().clone(),
        video,
        background: original.primary().background.clone(),
        protected_overlay_window_ids: request.protected_overlay_window_ids.clone(),
        transition_ms: None,
    };
    // Plan 231 D18: a camera change never retires the screen the scene on
    // stream keeps running; it only prevents a stop, never starts one.
    let keeps_screen = request.kind == SourceKind::Camera
        && camera_change_keeps_screen(state, &target_sources).await;
    let intent_id = begin_layout_intent_owned(
        state,
        None,
        SceneSourceNeeds {
            screen: preparation_needs.screen || keeps_screen,
            ..preparation_needs
        },
        Some(request),
        Some(&target_sources),
    )
    .await?;
    let mut prepared_identity = None;
    let result = run_explicit_camera_configuration_transaction(state, async {
        let live = source_liveness(state, &target_sources).await;
        let missing = missing_sources(preparation_needs, live);
        let prepared = async {
            let deadlines = start_missing_sources(
                state,
                intent_id,
                &params,
                preparation_needs,
                &missing,
                "source change",
            )
            .await?;
            prepared_identity = match request.kind {
                SourceKind::Camera => deadlines
                    .camera_admission
                    .as_ref()
                    .map(|identity| (identity.source_key.clone(), identity.generation)),
                SourceKind::Capture => deadlines
                    .screen_admission
                    .as_ref()
                    .map(|identity| (identity.source_key.clone(), identity.generation)),
                SourceKind::Microphone => None,
            };
            wait_for_sources_ready(
                state,
                intent_id,
                deadlines,
                preparation_needs,
                &target_sources,
                "source change",
            )
            .await
        }
        .await;
        if let Err(error) = prepared {
            // Single-owner native video adapters may have retired A to open B.
            // Re-open A only while this exact source/layout intent still owns the request.
            ensure_layout_intent_current(state, intent_id).await?;
            state
                .live_source_switch
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .validate_commit(request)
                .map_err(|error| anyhow::anyhow!(error.message()))?;
            let mut previous_needs = source_edit_needs(&original);
            match request.kind {
                SourceKind::Camera => previous_needs.camera |= previous.camera_id.is_some(),
                SourceKind::Capture => {
                    previous_needs.screen |=
                        previous.screen_id.is_some() || previous.window_id.is_some()
                }
                SourceKind::Microphone => {}
            }
            let previous_live = source_liveness(state, &previous).await;
            let missing_previous = missing_sources(previous_needs, previous_live);
            if !missing_previous.is_empty() {
                {
                    let mut coordinator = state
                        .live_source_switch
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    coordinator.previous_unavailable(request);
                    let snapshot = coordinator
                        .set_stage(request, SwitchStage::Restoring)
                        .map_err(|error| anyhow::anyhow!(error.message()))?;
                    state.emit_event("session.sources.changed", snapshot);
                }
                let restore = SceneConfigParams {
                    sources: previous.clone(),
                    layout: original.layout().clone(),
                    ..params.clone()
                };
                let restored = async {
                    let deadlines = start_missing_sources(
                        state,
                        intent_id,
                        &restore,
                        previous_needs,
                        &missing_previous,
                        "previous source restoration",
                    )
                    .await?;
                    wait_for_sources_ready(
                        state,
                        intent_id,
                        deadlines,
                        previous_needs,
                        &previous,
                        "previous source restoration",
                    )
                    .await
                }
                .await;
                if let Err(restore_error) = restored {
                    bail!("{error} Previous source restoration failed: {restore_error}");
                }
                state
                    .live_source_switch
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .previous_restored(request);
            }
            return Err(error);
        }
        let intents = state.layout_intents.lock().await;
        if intents.latest_intent_id != intent_id || state.latest_layout_intent_id() != intent_id {
            bail!("Source change was superseded by a newer scene intent.");
        }
        let _commit = state.scene_commit.lock().await;
        let recording = state.recording.lock().await;
        if !recording
            .as_ref()
            .is_some_and(|active| active.session_id == request.session_id && !active.stop_requested)
        {
            bail!("The session stopped before source publication.");
        }
        let mut scene = state.scene.lock().await;
        let camera = state.cameras.lock_main().await;
        let screen = state.preview_screen.lock().await;
        let mut compositor = state.compositor.lock().await;
        let camera_identity = crate::preview_camera::source_identity_locked(&camera);
        let screen_identity = crate::preview_screen::source_identity_locked(&screen);
        if preparation_needs.camera
            && camera_identity
                .as_ref()
                .is_none_or(|(key, _)| Some(key.id.as_str()) != target_sources.camera_id.as_deref())
        {
            bail!("The prepared camera generation was superseded.");
        }
        if preparation_needs.screen
            && screen_identity.as_ref().is_none_or(|(key, _)| {
                Some(key.id.as_str())
                    != target_sources
                        .window_id
                        .as_deref()
                        .or(target_sources.screen_id.as_deref())
            })
        {
            bail!("The prepared capture generation was superseded.");
        }
        if !compositor.source_edit_is_current(&original) {
            bail!("The scene changed while this source was preparing.");
        }
        if let Some(camera_id) = picked_camera {
            // Once more: the app may have said something while it opened.
            edit.dress(&state.cameras, camera_id);
        }
        let committed_layout = edit.layout().clone();
        let (status, snapshot) = {
            let mut coordinator = state
                .live_source_switch
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            coordinator
                .validate_commit(request)
                .map_err(|error| anyhow::anyhow!(error.message()))?;
            let unchanged = target_sources == previous && edit == original;
            let revision = if unchanged {
                compositor.status.scene_revision.unwrap_or(0)
            } else {
                next_scene_revision(
                    compositor.status.scene_revision,
                    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0),
                )
            };
            *scene = edit.primary().clone();
            let status = compositor.commit_source_edit(
                edit,
                revision,
                request,
                camera_identity,
                screen_identity,
            );
            let snapshot = if unchanged {
                coordinator.finish(request, SwitchStage::Applied, None)
            } else {
                coordinator.commit_video(request)
            }
            .expect("validated under same source mutex");
            (status, snapshot)
        };
        // Another screen or window can change whether the pointer is found
        // (Neon review, #3337).
        compositor.settle_and_tell(state);
        let committed_scene = scene.clone();
        drop(compositor);
        drop(screen);
        drop(camera);
        drop(scene);
        drop(recording);
        // The Studio's camera and screen pickers land here on macOS and
        // Windows, not in the scene commit below (W50).
        crate::recording::note_live_sources_in_voice_take(
            state,
            &committed_scene,
            &committed_layout,
        )
        .await;
        drop(_commit);
        drop(intents);
        state.emit_event("scene.changed", committed_scene);
        state.emit_event("compositor.status", status);
        state.emit_event("session.sources.changed", snapshot);
        // Retirement consults union needs for both output scenes.
        let retirement_needs = SceneSourceNeeds {
            screen: needs.screen || keeps_screen,
            ..needs
        };
        {
            let mut intents = state.layout_intents.lock().await;
            if intents.latest_intent_id == intent_id {
                intents.latest_needs_camera = retirement_needs.camera;
                intents.latest_needs_screen = retirement_needs.screen;
            }
        }
        retire_unused_sources_after_commit(state, intent_id, retirement_needs).await;
        Ok(())
    })
    .await;
    if result.is_err()
        && let Some(identity) = prepared_identity
    {
        cleanup_abandoned_source_candidate(state, intent_id, request, &identity).await;
    }
    result
}

async fn cleanup_abandoned_source_candidate(
    state: &AppState,
    intent_id: u64,
    request: &crate::live_source_switch::SourceSwitchParams,
    identity: &(crate::source_registry::SourceKey, u64),
) {
    use crate::live_source_switch::SourceKind;
    // Same intent -> scene-commit order as publication. No newer layout can
    // adopt this generation between checking its consumers and the stop CAS.
    let intents = state.layout_intents.lock().await;
    let _commit = state.scene_commit.lock().await;
    if intents.latest_intent_id > intent_id {
        let latest_id = intents
            .latest_sources
            .as_ref()
            .and_then(|sources| match request.kind {
                SourceKind::Camera => sources.camera_id.as_deref(),
                SourceKind::Capture => selected_screen_source_id(sources),
                SourceKind::Microphone => None,
            });
        if latest_id == Some(identity.0.id.as_str()) {
            return;
        }
        if intents.latest_sources.is_none()
            && match request.kind {
                SourceKind::Camera => intents.latest_needs_camera,
                SourceKind::Capture => intents.latest_needs_screen,
                SourceKind::Microphone => false,
            }
        {
            return;
        }
    }
    let used = state
        .compositor
        .lock()
        .await
        .source_edit_snapshot()
        .is_some_and(|edit| {
            edit.scenes().any(|scene| {
                scene.sources.iter().any(|source| {
                    source.visible && source.device_id.as_deref() == Some(identity.0.id.as_str())
                })
            })
        });
    if used {
        return;
    }
    {
        let coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Ok(snapshot) = coordinator.snapshot(&request.session_id)
            && snapshot.pending.as_ref().is_some_and(|pending| {
                pending.request_id != request.request_id
                    && pending.device_id.as_deref() == Some(identity.0.id.as_str())
            })
        {
            return;
        }
    }
    match request.kind {
        SourceKind::Camera => {
            let stop =
                crate::preview_camera::stop_abandoned_camera_generation(state, identity).await;
            drop(_commit);
            drop(intents);
            if let Some(stop) = stop {
                crate::preview_camera::finish_preview_camera_stop(stop).await;
            }
        }
        SourceKind::Capture => {
            let stop =
                crate::preview_screen::stop_abandoned_screen_generation(state, identity).await;
            drop(_commit);
            drop(intents);
            if let Some(stop) = stop {
                crate::preview_screen::finish_preview_screen_stop(stop).await;
            }
        }
        SourceKind::Microphone => {}
    }
}

async fn apply_scene_transaction(
    state: &AppState,
    mut params: SceneConfigParams,
    mutation_kind: MutationKind,
    target_sources_override: Option<&SourceSelection>,
    action_label: &'static str,
    requested_intent_id: Option<u64>,
    screen_demand: ScreenDemand,
) -> Result<LiveLayoutApplyStatus> {
    // First of all, before any intent: a recording whose picture is fixed
    // keeps the scene it started with, and so does the Preview.
    crate::recording::ensure_scene_can_change(state).await?;
    if let Some(blocker) = preset_selection_blocker(&params) {
        return Err(blocker.into());
    }

    crate::camera_pool::keep_running_cameras(state, &mut params.sources, &params.layout)
        .await
        .in_layout(&mut params.layout);
    let target_sources = target_sources_override.unwrap_or(&params.sources);
    let scene = scene_from_capture_config(params.clone());
    // A screen the vertical leg draws is needed like a composed one: it is
    // started (or switched to) before the commit and kept after it.
    let needs = transaction_source_needs(&scene, &params.sources, screen_demand);
    // Keep composition/readiness separate: retention may only prevent a stop.
    let retirement_needs = SceneSourceNeeds {
        screen: needs.screen || screen_demand.retain,
        ..needs
    };

    // Orientation classes imply the canvas (vertical = portrait) and the
    // encoder canvas is fixed at session start — crossing classes mid-session
    // is refused honestly in BOTH directions (the renderer hides cross-mode
    // scenes too; this is defense in depth). Scene switches WITHIN a class
    // stay fully live: sources, backgrounds, and any same-orientation preset.
    //
    // Judged BEFORE the layout intent is registered: a vertical-scene
    // transaction in a dual-orientation session lands on the SIMULCAST leg
    // only. It must never become the latest layout intent — that would cancel
    // an in-flight horizontal switch and overwrite which sources the
    // horizontal program is recorded as needing.
    if state.recording.lock().await.is_some() {
        let requested_vertical = params.layout.layout_preset.is_vertical();
        // An unknown running layout is treated as horizontal — the
        // conservative reading the pre-split blocker used.
        let running_vertical = {
            let compositor = state.compositor.lock().await;
            compositor
                .status
                .scene_layout
                .as_ref()
                .is_some_and(|layout| layout.layout_preset.is_vertical())
        };
        if running_vertical != requested_vertical {
            if requested_vertical && crate::compositor::has_compositor_simulcast_scene(state).await
            {
                return apply_simulcast_leg_scene(state, &params, scene, requested_intent_id).await;
            }
            bail!(
                "Switching between horizontal and vertical scenes changes the canvas orientation. Stop the session first."
            );
        }
    }

    let intent_id = begin_layout_intent_owned(
        state,
        requested_intent_id,
        retirement_needs,
        None,
        Some(&params.sources),
    )
    .await?;
    // The app made this layout for the camera its own sources name. Noted once,
    // now: the starts and the commit below read it back, so what the app says
    // while they wait is not lost.
    if let Some(camera_id) = target_sources.camera_id.as_deref() {
        crate::preview_camera::note_camera_background(state, camera_id, &params.layout).await;
    }
    let session_active = state.recording.lock().await.is_some();
    // Plan 216 D1: readiness covers only composition additions. Retention
    // owns intent/retirement only; `needs` alone owns readiness and resync.
    let readiness = {
        let camera = preview_camera_status(state).await;
        let screen = preview_screen_status(state).await;
        let compositor = state.compositor.lock().await;
        readiness_needs(
            needs,
            composed_and_running(
                already_composed_sources(compositor.composed_program_scene(), &scene),
                &camera,
                &screen,
            ),
        )
    };

    // This explicit scene/config intent owns camera-recovery supersession from
    // this point, including a same-generation Hot layout commit that never
    // crosses preview-camera start/stop admission. The later async coordinator
    // reconciliation publishes Idle truth; this edge shares the preview-camera
    // mutation authority with final native installation so a queued recovery
    // driver cannot cross the physical boundary in the meantime.
    run_explicit_camera_configuration_transaction(state, async {
        let live = source_liveness(state, target_sources).await;
        match plan_live_swap(mutation_kind, readiness, live) {
            ApplyMode::Hot => {
                let status =
                    commit_scene_for_intent(state, intent_id, &scene, &params, None).await?;
                retire_unused_sources_after_commit(state, intent_id, retirement_needs).await;
                resync_camera_capture_geometry_after_commit(state, intent_id, &params, needs).await;
                Ok(layout_apply_status(
                    intent_id,
                    if session_active { "hot" } else { "idle" },
                    scene,
                    status,
                    None,
                ))
            }
            ApplyMode::Warm => {
                let missing = missing_sources(readiness, live);
                let deadlines = start_missing_sources(
                    state,
                    intent_id,
                    &params,
                    readiness,
                    &missing,
                    action_label,
                )
                .await?;
                ensure_layout_intent_current(state, intent_id).await?;
                wait_for_sources_ready(
                    state,
                    intent_id,
                    deadlines,
                    readiness,
                    target_sources,
                    action_label,
                )
                .await?;
                // Swap-on-ready: the old layout rendered until this exact commit; the new
                // sources are already delivering fresh frames, so the swap is seamless.
                let message = if missing.is_empty() {
                    format!("Applied live {action_label}.")
                } else {
                    format!(
                        "Started {} mid-session, swapped on first fresh frames.",
                        missing.join(" + ")
                    )
                };
                let status = commit_scene_for_intent(
                    state,
                    intent_id,
                    &scene,
                    &params,
                    Some(message.clone()),
                )
                .await?;
                retire_unused_sources_after_commit(state, intent_id, retirement_needs).await;
                resync_camera_capture_geometry_after_commit(state, intent_id, &params, needs).await;
                Ok(layout_apply_status(
                    intent_id,
                    "warm",
                    scene,
                    status,
                    Some(message),
                ))
            }
            ApplyMode::Cold => {
                // classify_mutation never returns Cold for LayoutSetPreset; keep the
                // honest failure anyway rather than silently doing nothing.
                bail!("Layout preset change classified cold during an active session.");
            }
        }
    })
    .await
}

async fn run_explicit_camera_configuration_transaction<T>(
    state: &AppState,
    transaction: impl std::future::Future<Output = T>,
) -> T {
    let explicit_camera_mutation =
        begin_capture_recovery_explicit_camera_configuration_mutation(state).await;
    let result = transaction.await;
    explicit_camera_mutation.finish();
    reconcile_explicit_camera_configuration_change(state).await;
    result
}

/// An explicit vertical-leg request (the Vertical stream card, and the leg
/// re-derived after each program commit). Refused, never redirected, when
/// there is no running leg to receive it: the renderer can send one just as
/// the owner presses Stop, and the idle program must never become the
/// portrait leg scene.
async fn apply_simulcast_leg_request(
    state: &AppState,
    mut params: SceneConfigParams,
    requested_intent_id: Option<u64>,
) -> Result<LiveLayoutApplyStatus> {
    if let Some(blocker) = preset_selection_blocker(&params) {
        return Err(blocker.into());
    }
    if !params.layout.layout_preset.is_vertical() {
        bail!("The vertical stream only takes vertical scenes.");
    }
    if state.recording.lock().await.is_none()
        || !crate::compositor::has_compositor_simulcast_scene(state).await
    {
        bail!("The vertical stream is not live, so there is nothing to change.");
    }
    crate::camera_pool::keep_running_cameras(state, &mut params.sources, &params.layout)
        .await
        .in_layout(&mut params.layout);
    let scene = scene_from_capture_config(params.clone());
    apply_simulcast_leg_scene(state, &params, scene, requested_intent_id).await
}

/// Commit a vertical scene to the SIMULCAST leg of a running dual-orientation
/// session. The horizontal program is untouched: no layout intent is
/// registered, no source admission changes, and the primary scene revision
/// and layout stay exactly as they were. The echoed intent id is the caller's
/// (or the current latest) purely so the response shape is unchanged.
async fn apply_simulcast_leg_scene(
    state: &AppState,
    params: &SceneConfigParams,
    scene: Scene,
    requested_intent_id: Option<u64>,
) -> Result<LiveLayoutApplyStatus> {
    let mut intents = state.layout_intents.lock().await;
    let intent_id = requested_intent_id.unwrap_or(intents.latest_intent_id);
    let _commit = state.scene_commit.lock().await;
    {
        let camera = state.cameras.lock_main().await;
        let screen = state.preview_screen.lock().await;
        let _admission = state.lock_layout_source_admission();
        let mut coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(confirmed) =
            coordinator.supersede_with_video_health(&camera.status, &screen.status)
        {
            // Only a source transaction owns both legs. Fence its late native
            // publication while retaining the independently selected primary.
            let next = intents
                .latest_intent_id
                .max(state.latest_layout_intent_id())
                .saturating_add(1);
            intents.latest_intent_id = next;
            intents.latest_sources = Some(confirmed);
            state.publish_latest_layout_intent_id(next);
        }
    }
    let revision = {
        let compositor = state.compositor.lock().await;
        compositor.status.scene_revision
    };
    let revision = next_scene_revision(
        revision,
        u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0),
    );
    crate::compositor::update_compositor_simulcast_scene(
        state,
        crate::protocol::CompositorSceneUpdateParams {
            revision,
            scene: Some(scene.clone()),
            layout: params.layout.clone(),
            active_screen: None,
            // Plan 269 S4: the vertical leg glides with the program.
            transition_ms: params.transition_ms,
        },
    )
    .await;
    // A secondary layout edits composition, not the session's independently
    // selected sources. Source transactions own selection across both legs.
    let compositor_status = state.compositor.lock().await.status.clone();
    let status = SceneCommitStatus {
        applied: true,
        mode: "hot".to_string(),
        scene_revision: revision,
        scene: scene.clone(),
        compositor_status,
        message: None,
    };
    let framing = match params.layout.vertical_screen_framing {
        crate::protocol::VerticalScreenFraming::Fill => "fill",
        crate::protocol::VerticalScreenFraming::Fit => "fit",
    };
    let camera_framing = match params.layout.vertical_camera_framing {
        crate::protocol::VerticalCameraFraming::Fill => "fill",
        crate::protocol::VerticalCameraFraming::Fit => "fit",
    };
    tracing::info!(
        "[simulcast-leg] vertical scene changed live: {:?}, screen framing {framing}, camera framing {camera_framing}",
        params.layout.layout_preset
    );
    Ok(layout_apply_status(intent_id, "hot", scene, status, None))
}

#[cfg(test)]
async fn begin_layout_intent(
    state: &AppState,
    requested_intent_id: Option<u64>,
    needs: SceneSourceNeeds,
) -> Result<u64> {
    begin_layout_intent_owned(state, requested_intent_id, needs, None, None).await
}

async fn begin_layout_intent_owned(
    state: &AppState,
    requested_intent_id: Option<u64>,
    needs: SceneSourceNeeds,
    source_request: Option<&crate::live_source_switch::SourceSwitchParams>,
    target_sources: Option<&SourceSelection>,
) -> Result<u64> {
    let mut needs = needs;
    if let Some(edit) = state.compositor.lock().await.source_edit_snapshot() {
        for scene in edit.scenes().skip(1) {
            let auxiliary = required_scene_sources(scene);
            needs.camera |= auxiliary.camera;
            needs.screen |= auxiliary.screen;
        }
    }
    let mut intents = state.layout_intents.lock().await;
    let intent_id = requested_intent_id.unwrap_or_else(|| {
        intents
            .latest_intent_id
            .max(state.latest_layout_intent_id())
            .saturating_add(1)
            .max(1)
    });
    if intent_id
        <= intents
            .latest_intent_id
            .max(state.latest_layout_intent_id())
    {
        bail!(
            "Layout intent {intent_id} was superseded by newer intent {}.",
            intents.latest_intent_id
        );
    }
    let camera = state.cameras.lock_main().await;
    let screen = state.preview_screen.lock().await;
    let _source_admission = state.lock_layout_source_admission();
    {
        let mut coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(request) = source_request {
            coordinator
                .validate_commit(request)
                .map_err(|error| anyhow::anyhow!(error.message()))?;
        } else {
            coordinator.supersede_with_video_health(&camera.status, &screen.status);
        }
    }
    intents.latest_intent_id = intent_id;
    intents.latest_needs_camera = needs.camera;
    intents.latest_needs_screen = needs.screen;
    intents.latest_sources = target_sources.cloned();
    // Publish the registration linearization point before releasing the
    // mutex. Detached source workers use this mirror to reject an older
    // intent without taking the intent mutex under a preview-runtime lock.
    state.publish_latest_layout_intent_id(intent_id);
    Ok(intent_id)
}

async fn ensure_layout_intent_current(state: &AppState, intent_id: u64) -> Result<()> {
    let latest = state
        .layout_intents
        .lock()
        .await
        .latest_intent_id
        .max(state.latest_layout_intent_id());
    if latest != intent_id {
        bail!("Layout intent {intent_id} was superseded by newer intent {latest}.");
    }
    Ok(())
}

async fn wait_for_layout_intent_superseded(state: &AppState, intent_id: u64) -> u64 {
    loop {
        let latest = state
            .layout_intents
            .lock()
            .await
            .latest_intent_id
            .max(state.latest_layout_intent_id());
        if latest != intent_id {
            return latest;
        }
        sleep(LAYOUT_INTENT_CANCEL_POLL).await;
    }
}

async fn await_layout_source_admission<T: Send + 'static, R: Send + 'static>(
    state: &AppState,
    intent_id: u64,
    source_label: &'static str,
    source_task: &mut tokio::task::JoinHandle<R>,
    mut admission_ready: oneshot::Receiver<Option<T>>,
) -> Result<Option<T>> {
    tokio::select! {
        biased;
        result = &mut admission_ready => result.map_err(|_| {
            anyhow::anyhow!("{source_label} source startup ended before publishing admission ownership")
        }),
        _ = wait_for_layout_intent_superseded(state, intent_id) => {
            let latest = reconcile_superseded_source_start(
                state,
                source_label,
                source_task,
                &SourceStartAdmission::default(),
            )
            .await;
            bail!("Layout intent {intent_id} was superseded by newer intent {latest}.")
        }
    }
}

// Each argument is an independent part of the source-start race (intent,
// transition readiness, guarded peer readiness, and the owned task). Bundling
// them would hide those cancellation boundaries without reducing complexity.
#[allow(clippy::too_many_arguments)]
async fn await_layout_source_start<T: Send + 'static>(
    state: &AppState,
    intent_id: u64,
    timeout: Duration,
    source_task_owns_transition_timeout: bool,
    source_label: &'static str,
    restart_ready: Option<oneshot::Receiver<()>>,
    source_admission: SourceStartAdmission,
    readiness_guard: Option<SourceReadinessGuard>,
    mut source_task: tokio::task::JoinHandle<T>,
) -> Result<(T, Instant)> {
    if let Some(mut restart_ready) = restart_ready {
        tokio::select! {
            result = &mut source_task => {
                let deadline = Instant::now() + timeout;
                return result
                    .map(|value| (value, deadline))
                    .map_err(|error| anyhow::anyhow!("{source_label} source startup task failed: {error}"));
            },
            _ = wait_for_layout_intent_superseded(state, intent_id) => {
                let latest = reconcile_superseded_source_start(
                    state,
                    source_label,
                    &mut source_task,
                    &source_admission,
                ).await;
                bail!("Layout intent {intent_id} was superseded by newer intent {latest}.")
            },
            _ = &mut restart_ready => {}
        }
    }
    let guarded_source_label = readiness_guard.as_ref().map(|guard| guard.source_label);
    let guarded_readiness_failure = async {
        match readiness_guard.as_ref() {
            Some(guard) => wait_for_guarded_source_readiness_failure(state, guard).await,
            None => std::future::pending::<String>().await,
        }
    };
    tokio::pin!(guarded_readiness_failure);
    if source_task_owns_transition_timeout {
        return tokio::select! {
            result = &mut source_task => result
                // A camera transition owns its bounded command response. Its
                // layout first-frame budget starts only after that response;
                // racing it with another identical 15s timer aborted a valid
                // operator generation while it waited behind stale recovery.
                .map(|value| (value, Instant::now() + timeout))
                .map_err(|error| anyhow::anyhow!("{source_label} source startup task failed: {error}")),
            _ = wait_for_layout_intent_superseded(state, intent_id) => {
                let latest = reconcile_superseded_source_start(
                    state,
                    source_label,
                    &mut source_task,
                    &source_admission,
                ).await;
                bail!("Layout intent {intent_id} was superseded by newer intent {latest}.")
            }
            failure = &mut guarded_readiness_failure => {
                source_task.abort();
                cancel_pending_source_start_for_intent(
                    state,
                    intent_id,
                    source_label,
                    source_admission.camera.as_ref(),
                    source_admission.screen.as_ref(),
                )
                .await;
                if let Some(guarded_source_label) = guarded_source_label
                    && guarded_source_label != source_label
                {
                    cancel_pending_source_start_for_intent(
                        state,
                        intent_id,
                        guarded_source_label,
                        readiness_guard
                            .as_ref()
                            .and_then(|guard| guard.admission.camera.as_ref()),
                        readiness_guard
                            .as_ref()
                            .and_then(|guard| guard.admission.screen.as_ref()),
                    )
                    .await;
                }
                bail!(failure)
            }
        };
    }
    let deadline = Instant::now() + timeout;
    tokio::select! {
        result = &mut source_task => result
            .map(|value| (value, deadline))
            .map_err(|error| anyhow::anyhow!("{source_label} source startup task failed: {error}")),
        _ = wait_for_layout_intent_superseded(state, intent_id) => {
            let latest = reconcile_superseded_source_start(
                state,
                source_label,
                &mut source_task,
                &source_admission,
            ).await;
            bail!("Layout intent {intent_id} was superseded by newer intent {latest}.")
        }
        _ = tokio::time::sleep_until(deadline) => {
            let failure_detail = source_start_failure_detail(state, source_label).await;
            source_task.abort();
            cancel_pending_source_start_for_intent(
                state,
                intent_id,
                source_label,
                source_admission.camera.as_ref(),
                source_admission.screen.as_ref(),
            )
            .await;
            bail!(
                "Layout intent {intent_id} timed out while starting {source_label} within {}s.{failure_detail}",
                timeout.as_secs(),
            );
        }
        failure = &mut guarded_readiness_failure => {
            source_task.abort();
            cancel_pending_source_start_for_intent(
                state,
                intent_id,
                source_label,
                source_admission.camera.as_ref(),
                source_admission.screen.as_ref(),
            )
            .await;
            if let Some(guarded_source_label) = guarded_source_label
                && guarded_source_label != source_label
            {
                cancel_pending_source_start_for_intent(
                    state,
                    intent_id,
                    guarded_source_label,
                    readiness_guard
                        .as_ref()
                        .and_then(|guard| guard.admission.camera.as_ref()),
                    readiness_guard
                        .as_ref()
                        .and_then(|guard| guard.admission.screen.as_ref()),
                )
                .await;
            }
            bail!(failure)
        }
    }
}

async fn wait_for_guarded_source_readiness_failure(
    state: &AppState,
    guard: &SourceReadinessGuard,
) -> String {
    tokio::time::sleep_until(guard.deadline).await;
    let readiness = source_readiness(state, &guard.target_sources).await;
    let needs = match guard.source_label {
        "camera" => SceneSourceNeeds {
            camera: true,
            screen: false,
        },
        "screen" => SceneSourceNeeds {
            camera: false,
            screen: true,
        },
        _ => SceneSourceNeeds::default(),
    };
    if missing_sources(needs, readiness.live).is_empty() {
        return std::future::pending::<String>().await;
    }
    let detail =
        missing_readiness_messages(needs, &readiness, Some(&guard.target_sources)).join("; ");
    format!(
        "Live source device switch blocked after {} ({}s) exceeded its source-start/readiness budget: {detail}. The previous layout is still live.",
        guard.source_label,
        warm_source_start_timeout(guard.source_label).as_secs()
    )
}

async fn source_start_failure_detail(state: &AppState, source_label: &str) -> String {
    if source_label != "screen" {
        return String::new();
    }
    let status = preview_screen_status(state).await;
    if status.state != PreviewScreenState::Failed {
        return String::new();
    }
    status
        .message
        .as_deref()
        .map(|message| format!(" Screen error: {message}"))
        .unwrap_or_default()
}

async fn reconcile_superseded_source_start<T: Send + 'static>(
    state: &AppState,
    source_label: &'static str,
    source_task: &mut tokio::task::JoinHandle<T>,
    admission: &SourceStartAdmission,
) -> u64 {
    // The command task is only a disposable waiter. Every admitted native
    // generation already has a detached process owner, so aborting here cannot
    // orphan physical handles. Exact identity then invalidates only work still
    // owned by the superseded intent; a same-key newer intent transfers the
    // owner first and makes this CAS harmlessly miss.
    source_task.abort();
    match source_label {
        "camera" => {
            if let Some(stop) = match admission.camera.as_ref() {
                Some(expected) => begin_preview_camera_stop_if_starting(state, expected).await,
                None => None,
            } {
                let _ = finish_preview_camera_stop(stop).await;
            }
        }
        "screen" => {
            if let Some(expected) = admission.screen.as_ref() {
                let transition = acquire_preview_screen_transition(state).await;
                if let Some(stop) = begin_preview_screen_stop_if_starting_with_transition(
                    state, transition, expected,
                )
                .await
                {
                    let _ = finish_preview_screen_stop(stop).await;
                }
            }
        }
        _ => {}
    }
    state.latest_layout_intent_id()
}

async fn cancel_pending_source_start_for_intent(
    state: &AppState,
    intent_id: u64,
    source_label: &'static str,
    expected_camera: Option<&PreviewCameraStartingIdentity>,
    expected_screen: Option<&PreviewScreenStartingIdentity>,
) {
    match source_label {
        "camera" => {
            let Some(expected_camera) = expected_camera else {
                // A disposable command waiter cannot prove which camera
                // generation it owns. Its persistent transition supervisor
                // remains responsible; only readiness cleanup carrying an
                // exact sampled identity may invalidate a camera generation.
                return;
            };
            let stop = {
                let intents = state.layout_intents.lock().await;
                if intents.latest_intent_id != intent_id
                    || state.latest_layout_intent_id() != intent_id
                {
                    None
                } else {
                    begin_preview_camera_stop_if_starting(state, expected_camera).await
                }
            };
            if let Some(stop) = stop {
                let _ = finish_preview_camera_stop(stop).await;
            }
        }
        "screen" => {
            let Some(expected_screen) = expected_screen else {
                // As with camera, only a caller carrying the exact admitted
                // screen generation may cancel it. A public start or newer
                // layout can otherwise race the timeout sample.
                return;
            };
            let transition = acquire_preview_screen_transition(state).await;
            let stop = {
                let intents = state.layout_intents.lock().await;
                if intents.latest_intent_id != intent_id
                    || state.latest_layout_intent_id() != intent_id
                {
                    None
                } else {
                    begin_preview_screen_stop_if_starting_with_transition(
                        state,
                        transition,
                        expected_screen,
                    )
                    .await
                }
            };
            if let Some(stop) = stop {
                let _ = finish_preview_screen_stop(stop).await;
            }
        }
        _ => {}
    }
}

async fn cancel_expired_source_starts_and_refresh_readiness(
    state: &AppState,
    intent_id: u64,
    needs: SceneSourceNeeds,
    sampled_readiness: &SourceReadiness,
    camera_admission: Option<&PreviewCameraStartingIdentity>,
    screen_admission: Option<&PreviewScreenStartingIdentity>,
    target_sources: &SourceSelection,
) -> SourceReadiness {
    if needs.camera && !sampled_readiness.live.camera {
        cancel_pending_source_start_for_intent(state, intent_id, "camera", camera_admission, None)
            .await;
    }
    if needs.screen && !sampled_readiness.live.screen {
        cancel_pending_source_start_for_intent(state, intent_id, "screen", None, screen_admission)
            .await;
    }
    source_readiness(state, target_sources).await
}

async fn commit_scene_for_intent(
    state: &AppState,
    intent_id: u64,
    scene: &Scene,
    params: &SceneConfigParams,
    message: Option<String>,
) -> Result<SceneCommitStatus> {
    // Keep registration and the commit edge mutually exclusive. Warm-up never holds
    // this guard, so a new request can supersede an older waiter immediately.
    let intents = state.layout_intents.lock().await;
    if intents.latest_intent_id != intent_id || state.latest_layout_intent_id() != intent_id {
        bail!(
            "Layout intent {intent_id} was superseded by newer intent {}.",
            intents.latest_intent_id
        );
    }
    let status = commit_scene_with_layout_at_time_with_policy(
        state,
        scene,
        params.layout.clone(),
        message,
        u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0),
        false,
        params.transition_ms,
        Some(&params.sources),
    )
    .await?;
    drop(intents);
    Ok(status)
}

fn layout_apply_status(
    intent_id: u64,
    mode: &str,
    scene: Scene,
    status: SceneCommitStatus,
    message: Option<String>,
) -> LiveLayoutApplyStatus {
    // Rendering is latest-wins: a frame at or beyond the committed revision
    // proves this commit was satisfied or superseded by newer committed truth.
    let presentation_proven = status
        .compositor_status
        .frame_scene_revision
        .is_some_and(|revision| revision >= status.scene_revision);
    LiveLayoutApplyStatus {
        applied: true,
        mode: mode.to_string(),
        scene_revision: status.scene_revision,
        scene,
        intent_id,
        compositor_status: status.compositor_status,
        presentation_proven,
        message,
    }
}

async fn start_missing_sources(
    state: &AppState,
    intent_id: u64,
    params: &SceneConfigParams,
    needs: SceneSourceNeeds,
    missing: &[&'static str],
    action_label: &'static str,
) -> Result<SourceReadinessDeadlines> {
    let ffmpeg_path = active_recording_ffmpeg_path(state).await;
    let mut readiness_deadlines = SourceReadinessDeadlines::starting_now(needs);
    for source in missing {
        ensure_layout_intent_current(state, intent_id).await?;
        match *source {
            "camera" => {
                // Always cross camera admission, even when the same device is
                // already Starting. Ordinary same-key starts join there, while
                // a recovery-owned Starting generation is superseded by this
                // operator intent. Skipping the call stranded the layout wait
                // when recovery was invalidated between native stop and spawn.
                let (admission_ready_tx, admission_ready_rx) = oneshot::channel();
                let mut start = tokio::spawn(start_preview_camera_for_layout(
                    state.clone(),
                    PreviewCameraStartParams {
                        sources: params.sources.clone(),
                        layout: params.layout.clone(),
                        video: params.video.clone().unwrap_or_else(fallback_video_settings),
                        ffmpeg_path: ffmpeg_path.clone(),
                    },
                    intent_id,
                    admission_ready_tx,
                ));
                let camera_admission = await_layout_source_admission(
                    state,
                    intent_id,
                    "camera",
                    &mut start,
                    admission_ready_rx,
                )
                .await?;
                let source_admission = SourceStartAdmission {
                    camera: camera_admission.clone(),
                    screen: None,
                };
                let (start, deadline) = await_layout_source_start(
                    state,
                    intent_id,
                    warm_source_start_timeout("camera"),
                    true,
                    "camera",
                    None,
                    source_admission,
                    missing.contains(&"screen").then(|| SourceReadinessGuard {
                        source_label: "screen",
                        deadline: readiness_deadlines
                            .screen
                            .expect("needed screen source must have a readiness deadline"),
                        target_sources: params.sources.clone(),
                        admission: SourceStartAdmission {
                            camera: None,
                            screen: readiness_deadlines.screen_admission.clone(),
                        },
                    }),
                    start,
                )
                .await?;
                readiness_deadlines.camera = Some(deadline);
                readiness_deadlines.camera_admission =
                    camera_admission.or(start.admitted_starting_identity);
                let status = start.status;
                if matches!(
                    status.state,
                    PreviewCameraState::Failed
                        | PreviewCameraState::DeviceMissing
                        | PreviewCameraState::PermissionNeeded
                ) {
                    return Err(source_start_failure(
                        state,
                        intent_id,
                        format!(
                            "Camera failed to start for the live {action_label} ({:?}): {}",
                            status.state,
                            status.message.unwrap_or_else(|| "no detail".to_string())
                        ),
                    )
                    .await);
                }
            }
            "screen" => {
                // Always cross screen admission. A same-key layout join must
                // transfer timeout ownership to the newest intent, while a
                // stale different-key task must be rejected without changing
                // the generation.
                let (restart_ready_tx, restart_ready_rx) = oneshot::channel();
                let (admission_ready_tx, admission_ready_rx) = oneshot::channel();
                let mut start = tokio::spawn(start_preview_screen_for_live_switch(
                    state.clone(),
                    PreviewScreenStartParams {
                        sources: params.sources.clone(),
                        video: params.video.clone().unwrap_or_else(fallback_video_settings),
                        protected_overlay_window_ids: params.protected_overlay_window_ids.clone(),
                        ffmpeg_path: ffmpeg_path.clone(),
                    },
                    restart_ready_tx,
                    intent_id,
                    admission_ready_tx,
                ));
                let screen_admission = await_layout_source_admission(
                    state,
                    intent_id,
                    "screen",
                    &mut start,
                    admission_ready_rx,
                )
                .await?;
                let source_admission = SourceStartAdmission {
                    camera: None,
                    screen: screen_admission.clone(),
                };
                let (start, deadline) = await_layout_source_start(
                    state,
                    intent_id,
                    warm_source_start_timeout("screen"),
                    false,
                    "screen",
                    Some(restart_ready_rx),
                    source_admission,
                    None,
                    start,
                )
                .await?;
                readiness_deadlines.screen = Some(deadline);
                readiness_deadlines.screen_admission =
                    screen_admission.or(start.admitted_starting_identity);
                let status = start.status;
                if matches!(
                    status.state,
                    PreviewScreenState::Failed
                        | PreviewScreenState::SourceMissing
                        | PreviewScreenState::PermissionNeeded
                ) {
                    return Err(source_start_failure(
                        state,
                        intent_id,
                        format!(
                            "Screen capture failed to start for the live {action_label} ({:?}): {}",
                            status.state,
                            status.message.unwrap_or_else(|| "no detail".to_string())
                        ),
                    )
                    .await);
                }
            }
            other => bail!("Unknown source kind {other} for live layout switch."),
        }
    }
    Ok(readiness_deadlines)
}

/// The error for a source start that ended Failed, missing or without
/// permission. Supersession wins: a newer intent stops the sources it does not
/// compose (a stopped screen reads `SourceMissing`), and a superseded waiter's
/// joined start can return that stopped status before its supersession watcher
/// is polled. Both are ready together under load and `select!` picks one at
/// random, so without this check the older intent reported the newer one's
/// retirement as its own capture failure. The newer intent always registers
/// before it retires anything, so this check cannot miss it.
async fn source_start_failure(state: &AppState, intent_id: u64, failure: String) -> anyhow::Error {
    match ensure_layout_intent_current(state, intent_id).await {
        Err(superseded) => superseded,
        Ok(()) => anyhow::anyhow!(failure),
    }
}

async fn active_recording_ffmpeg_path(state: &AppState) -> Option<String> {
    state
        .recording
        .lock()
        .await
        .as_ref()
        .map(|recording| recording.ffmpeg_path.clone())
}

async fn wait_for_sources_ready(
    state: &AppState,
    intent_id: u64,
    deadlines: SourceReadinessDeadlines,
    needs: SceneSourceNeeds,
    target_sources: &SourceSelection,
    action_label: &'static str,
) -> Result<()> {
    loop {
        ensure_layout_intent_current(state, intent_id).await?;
        let readiness = source_readiness(state, target_sources).await;
        if missing_sources(needs, readiness.live).is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        let mut expired = Vec::new();
        let mut expired_kinds: Vec<&'static str> = Vec::new();
        if needs.camera
            && !readiness.live.camera
            && deadlines.camera.is_some_and(|deadline| now >= deadline)
        {
            expired.push(format!(
                "camera ({}s)",
                warm_source_start_timeout("camera").as_secs()
            ));
            expired_kinds.push("camera");
        }
        if needs.screen
            && !readiness.live.screen
            && deadlines.screen.is_some_and(|deadline| now >= deadline)
        {
            expired.push(format!(
                "screen ({}s)",
                warm_source_start_timeout("screen").as_secs()
            ));
            expired_kinds.push("screen");
        }
        if !expired.is_empty() {
            // A native source may publish Live after the sample above but
            // before timeout cancellation reaches preview admission. The
            // conditional stop CAS preserves that Live owner; accept it here
            // instead of returning an error after the target became ready.
            let readiness = cancel_expired_source_starts_and_refresh_readiness(
                state,
                intent_id,
                needs,
                &readiness,
                deadlines.camera_admission.as_ref(),
                deadlines.screen_admission.as_ref(),
                target_sources,
            )
            .await;
            if missing_sources(needs, readiness.live).is_empty() {
                return Ok(());
            }
            let still_missing_kinds = missing_sources(needs, readiness.live);
            let still_missing =
                missing_readiness_messages(needs, &readiness, Some(target_sources)).join("; ");
            // Name the source that ran out its budget and is still missing;
            // with both gone, the first expired one.
            let kind = expired_kinds
                .iter()
                .find(|kind| still_missing_kinds.contains(kind))
                .or(still_missing_kinds.first())
                .copied()
                .unwrap_or("camera");
            return Err(LayoutSourceNotReady {
                kind,
                message: format!(
                    "Live {action_label} blocked after {} exceeded its source-start/readiness budget: {still_missing}.",
                    expired.join(" + ")
                ),
            }
            .into());
        }
        sleep(WARM_SOURCE_POLL).await;
    }
}

/// A hot preset switch keeps the live camera session, but AVFoundation output
/// geometry is fixed at session start — a session capturing the inset overlay
/// box keeps delivering 720p-class frames after the scene goes full-canvas
/// (and vice versa). Re-derive the capture box after the commit and restart
/// the camera in the background when it no longer matches; reuse refuses
/// mismatched geometry, so the start lands as a real restart. The compositor
/// holds the last frame across the restart, so the swap is a brief hold, not
/// a blank slot.
async fn resync_camera_capture_geometry_after_commit(
    state: &AppState,
    intent_id: u64,
    params: &SceneConfigParams,
    needs: SceneSourceNeeds,
) {
    if !needs.camera {
        return;
    }
    // NEVER restart the camera while a capture session owns the pipeline: the
    // encoder assumes fixed camera frame geometry, and a mid-stream restart
    // that re-derives it misreads buffers as color garbage and can kill the
    // take (0.9.53–0.9.57 regression, owner-reported on a live scene switch).
    // Stale geometry mid-session is the long-standing correct behavior — the
    // scene math absorbs the scale — and the next idle commit re-syncs it.
    if state.recording.lock().await.is_some() {
        return;
    }
    let video = params.video.clone().unwrap_or_else(fallback_video_settings);
    if !camera_capture_geometry_is_stale(state, &params.layout, &video).await {
        return;
    }
    let layout = params.layout.clone();
    let start_params = PreviewCameraStartParams {
        sources: params.sources.clone(),
        layout: params.layout.clone(),
        video: video.clone(),
        ffmpeg_path: active_recording_ffmpeg_path(state).await,
    };
    let resync_state = state.clone();
    state.spawn_process_task(async move {
        // Settle first: browsing scenes fires a commit per click, and an
        // immediate restart per click stacks camera restarts on top of each
        // other — overlapping warm-ups misread renegotiation buffers as color
        // garbage and cycle the device off/on in plain view (owner-reported on
        // 0.9.63 scene motion, same family as the 0.9.51 retry storm). Waiting
        // out the settle window means only the LAST switch restarts the
        // camera, well after any 320ms scene glide has landed.
        sleep(CAMERA_GEOMETRY_RESYNC_SETTLE).await;
        let still_current = {
            let intents = resync_state.layout_intents.lock().await;
            intents.latest_intent_id == intent_id
                && resync_state.latest_layout_intent_id() == intent_id
                && intents.latest_needs_camera
        };
        if !still_current {
            return;
        }
        run_camera_geometry_resync_after_settle(
            resync_state,
            start_params,
            layout,
            video,
            intent_id,
        )
        .await;
    });
}

async fn run_camera_geometry_resync_after_settle(
    state: AppState,
    params: PreviewCameraStartParams,
    layout: LayoutSettings,
    video: VideoSettings,
    layout_intent_id: u64,
) {
    // Recording startup owns this fence from admission until `recording` is
    // published. Owning the same edge makes the decision and the complete
    // camera restart atomic with respect to startup: either resync finishes
    // first, or startup publishes recording truth and resync stands down.
    let _session_start_fence = state
        .session_start_source_transition_fence
        .clone()
        .lock_owned()
        .await;

    // Re-check every prerequisite after waiting for the fence. A session,
    // shutdown, or newer scene may have become authoritative while queued,
    // or another owner may already have installed matching geometry.
    if state.process_shutdown_requested() || state.recording.lock().await.is_some() {
        return;
    }
    let still_current = {
        let intents = state.layout_intents.lock().await;
        intents.latest_intent_id == layout_intent_id && intents.latest_needs_camera
    };
    if !still_current || !camera_capture_geometry_is_stale(&state, &layout, &video).await {
        return;
    }

    let _ = start_camera_geometry_resync_for_layout(state, params, layout_intent_id).await;
}

async fn start_camera_geometry_resync_for_layout(
    state: AppState,
    params: PreviewCameraStartParams,
    layout_intent_id: u64,
) -> crate::protocol::PreviewCameraStatus {
    // Geometry resync is delayed layout work, not an independent operator
    // command. Carry the originating intent through camera admission so a
    // newer scene that registers after the settle checks still wins at the
    // final source-registry/native-install linearization points.
    let (admission_ready, discarded_admission) = oneshot::channel();
    drop(discarded_admission);
    start_preview_camera_for_layout_until_transition_complete(
        state,
        params,
        layout_intent_id,
        admission_ready,
    )
    .await
    .status
}

async fn retire_unused_sources_after_commit(
    state: &AppState,
    intent_id: u64,
    needs: SceneSourceNeeds,
) {
    let mut needs = needs;
    {
        let compositor = state.compositor.lock().await;
        let iso = compositor.source_iso_capture_needs();
        needs.camera |= iso.camera;
        needs.screen |= iso.screen;
        if let Some(edit) = compositor.source_edit_snapshot() {
            let current = source_edit_needs(&edit);
            needs.camera |= current.camera;
            needs.screen |= current.screen;
        }
    }
    if !needs.screen {
        // Startup owns this admission fence until ISO consumers are installed.
        // Never hold a compositor guard while admitting a preview stop: source
        // publication takes preview-runtime locks before the compositor lock.
        let admission = state.session_start_source_transition_fence.lock().await;
        let transition = acquire_preview_screen_transition(state).await;
        let stop = {
            let intents = state.layout_intents.lock().await;
            let iso = state.compositor.lock().await.source_iso_capture_needs();
            if intents.latest_intent_id == intent_id
                && state.latest_layout_intent_id() == intent_id
                && !intents.latest_needs_screen
                && !iso.screen
            {
                Some(begin_preview_screen_stop_with_transition(state, transition).await)
            } else {
                None
            }
        };
        drop(admission);
        if let Some(stop) = stop {
            let _ = finish_preview_screen_stop(stop).await;
        }
    }
    if needs.camera {
        return;
    }

    let grace_state = state.clone();
    state.spawn_process_task(async move {
        sleep(UNUSED_CAMERA_STOP_GRACE).await;
        retire_unused_camera_after_grace(&grace_state, intent_id).await;
    });
}

async fn retire_unused_camera_after_grace(state: &AppState, intent_id: u64) {
    let admission = state.session_start_source_transition_fence.lock().await;
    let stop = {
        let intents = state.layout_intents.lock().await;
        let iso = state.compositor.lock().await.source_iso_capture_needs();
        // Recheck after the grace and startup waits. Selection and membership
        // may have changed since the layout scheduled this cleanup.
        if intents.latest_intent_id == intent_id
            && state.latest_layout_intent_id() == intent_id
            && !intents.latest_needs_camera
            && !iso.camera
        {
            Some(begin_preview_camera_stop(state).await)
        } else {
            None
        }
    };
    drop(admission);
    if let Some(stop) = stop {
        let _ = finish_preview_camera_stop(stop).await;
    }
}

/// Terminal ISO cleanup has no live layout-intent token: Stop invalidates it.
/// Reconcile against current consumers instead, fenced against a new capture
/// and scene commit. Callers retiring startup resources must schedule this
/// after releasing startup admission, never await it while owning that fence.
pub(crate) async fn reconcile_source_iso_capture_demand(state: &AppState) {
    let admission = state.session_start_source_transition_fence.lock().await;
    let screen_transition = acquire_preview_screen_transition(state).await;
    let intents = state.layout_intents.lock().await;
    let commit = state.scene_commit.lock().await;
    let fallback_needs = {
        let scene = state.scene.lock().await;
        required_scene_sources(&scene)
    };
    let (needs, camera_identity, screen_identity) = {
        // Same preview -> compositor order as source publication. Never carry
        // these guards into the generation-CAS stop helpers below.
        let camera = state.cameras.lock_main().await;
        let screen = state.preview_screen.lock().await;
        let compositor = state.compositor.lock().await;
        let mut needs = compositor
            .source_edit_snapshot()
            .as_ref()
            .map_or(fallback_needs, source_edit_needs);
        let iso = compositor.source_iso_capture_needs();
        needs.camera |= iso.camera;
        needs.screen |= iso.screen;
        if intents.latest_intent_id == state.latest_layout_intent_id() {
            // A warm visible layout owns its producer before scene commit.
            // Invalidated pre-Stop intent fields have no such authority.
            needs.camera |= intents.latest_needs_camera;
            needs.screen |= intents.latest_needs_screen;
        }
        // A pending native start owns its admission. Failed/stalled active
        // generations still need teardown when their last consumer leaves.
        let camera_identity = (camera.status.state != PreviewCameraState::Starting)
            .then(|| crate::preview_camera::source_identity_locked(&camera))
            .flatten();
        let screen_identity = (screen.status.state != PreviewScreenState::Starting)
            .then(|| crate::preview_screen::source_identity_locked(&screen))
            .flatten();
        (needs, camera_identity, screen_identity)
    };
    let camera_stop = if !needs.camera
        && let Some(identity) = camera_identity
    {
        crate::preview_camera::stop_abandoned_camera_generation(state, &identity).await
    } else {
        None
    };
    let screen_stop = if !needs.screen
        && let Some(identity) = screen_identity
    {
        crate::preview_screen::stop_abandoned_screen_generation(state, &identity).await
    } else {
        None
    };
    drop(commit);
    drop(intents);
    drop(admission);
    // Supervisors now own physical teardown and startup observes their source
    // transition tickets. Keep the screen transition through its completion.
    if let Some(stop) = screen_stop {
        let _ = finish_preview_screen_stop(stop).await;
    }
    drop(screen_transition);
    if let Some(stop) = camera_stop {
        let _ = finish_preview_camera_stop(stop).await;
    }
}

fn missing_readiness_messages(
    needs: SceneSourceNeeds,
    readiness: &SourceReadiness,
    target_sources: Option<&SourceSelection>,
) -> Vec<String> {
    let mut messages = Vec::new();
    if needs.camera && !readiness.live.camera {
        // "Never delivered" and "went stale" are different failures: the first
        // is a dead session or claimed device (Cam Link class), the second a
        // stalled-but-once-working stream. Say which one it was.
        let status = &readiness.camera_status;
        let never_delivered = status.frames_captured == 0
            && status.sequence.is_none()
            && readiness.camera_frame.is_none();
        let label = if never_delivered {
            "camera session never delivered a frame"
        } else {
            "camera frames stopped or went stale"
        };
        messages.push(format!(
            "{label} ({})",
            camera_readiness_detail(readiness, target_sources)
        ));
    }
    if needs.screen && !readiness.live.screen {
        messages.push(format!(
            "screen/window produced no initial frame for the selected source ({})",
            screen_readiness_detail(readiness, target_sources)
        ));
    }
    messages
}

fn camera_readiness_detail(
    readiness: &SourceReadiness,
    target_sources: Option<&SourceSelection>,
) -> String {
    let status = &readiness.camera_status;
    let frame_age_ms = readiness
        .camera_frame
        .map(|frame| frame.frame_age_ms)
        .or(status.frame_age_ms);
    format!(
        "state: {}, target: {}, current: {}, frames captured: {}, dropped: {}, latest sequence: {}, latest frame age: {}",
        camera_state_label(&status.state),
        target_sources
            .and_then(|sources| sources.camera_id.as_deref())
            .unwrap_or("none"),
        status.camera_id.as_deref().unwrap_or("none"),
        status.frames_captured,
        status.dropped_frames,
        format_optional_u64(
            readiness
                .camera_frame
                .map(|frame| frame.sequence)
                .or(status.sequence)
        ),
        format_age_ms(frame_age_ms)
    )
}

fn screen_readiness_detail(
    readiness: &SourceReadiness,
    target_sources: Option<&SourceSelection>,
) -> String {
    let status = &readiness.screen_status;
    let frame_age_ms = readiness
        .screen_frame
        .map(|frame| frame.frame_age_ms)
        .or(status.frame_age_ms);
    let failure = if status.state == PreviewScreenState::Failed {
        status
            .message
            .as_deref()
            .map(|message| format!(", error: {message}"))
            .unwrap_or_default()
    } else {
        String::new()
    };
    format!(
        "state: {}, target: {}, current: {}, frames captured: {}, latest sequence: {}, latest frame age: {}{}",
        screen_state_label(&status.state),
        target_sources
            .and_then(selected_screen_source_id)
            .unwrap_or("none"),
        status.source_id.as_deref().unwrap_or("none"),
        status.frames_captured,
        format_optional_u64(
            readiness
                .screen_frame
                .map(|frame| frame.sequence)
                .or(status.sequence)
        ),
        format_age_ms(frame_age_ms),
        failure
    )
}

fn camera_state_label(state: &PreviewCameraState) -> &'static str {
    match state {
        PreviewCameraState::Disconnected => "disconnected",
        PreviewCameraState::DeviceMissing => "device-missing",
        PreviewCameraState::PermissionNeeded => "permission-needed",
        PreviewCameraState::Starting => "starting",
        PreviewCameraState::Live => "live",
        PreviewCameraState::Failed => "failed",
    }
}

fn screen_state_label(state: &PreviewScreenState) -> &'static str {
    match state {
        PreviewScreenState::SourceMissing => "source-missing",
        PreviewScreenState::PermissionNeeded => "permission-needed",
        PreviewScreenState::Starting => "starting",
        PreviewScreenState::Live => "live",
        PreviewScreenState::Failed => "failed",
    }
}

fn format_optional_u64(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "none".to_string())
}

fn format_age_ms(value: Option<u64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "none".to_string())
}

pub async fn commit_scene_with_current_layout(
    state: &AppState,
    scene: &Scene,
) -> Result<SceneCommitStatus> {
    let layout = {
        let compositor = state.compositor.lock().await;
        compositor
            .status
            .scene_layout
            .clone()
            .unwrap_or_else(default_layout_settings)
    };
    let layout = LayoutSettings {
        source_visibility: crate::scene::source_visibility_from_scene(
            scene,
            layout.source_visibility,
        ),
        ..layout
    };
    commit_scene_with_layout(state, scene, layout, None).await
}

pub async fn commit_scene_with_layout(
    state: &AppState,
    scene: &Scene,
    layout: crate::protocol::LayoutSettings,
    message: Option<String>,
) -> Result<SceneCommitStatus> {
    commit_scene_with_layout_with_transition(state, scene, layout, message, None).await
}

pub async fn commit_scene_with_layout_with_transition(
    state: &AppState,
    scene: &Scene,
    layout: crate::protocol::LayoutSettings,
    message: Option<String>,
    transition_ms: Option<u32>,
) -> Result<SceneCommitStatus> {
    let now_millis = u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0);
    commit_scene_with_layout_at_time_with_policy(
        state,
        scene,
        layout,
        message,
        now_millis,
        false,
        transition_ms,
        None,
    )
    .await
}

/// The scene the app loads while nothing records, with the `sources` its
/// config selects: Focus zoom and Point place the pointer by them, and
/// without them had no pointer (or the last session's) in the Preview.
pub async fn commit_idle_scene_with_layout(
    state: &AppState,
    scene: &Scene,
    layout: crate::protocol::LayoutSettings,
    message: Option<String>,
    sources: &SourceSelection,
) -> Result<SceneCommitStatus> {
    if let Some(camera_id) = sources.camera_id.as_deref() {
        state.cameras.note_background(camera_id, &layout);
    }
    let now_millis = u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0);
    commit_scene_with_layout_at_time_with_policy(
        state,
        scene,
        layout,
        message,
        now_millis,
        true,
        None,
        Some(sources),
    )
    .await
}

#[cfg(test)]
async fn commit_scene_with_layout_at_time(
    state: &AppState,
    scene: &Scene,
    layout: crate::protocol::LayoutSettings,
    message: Option<String>,
    now_millis: u64,
) -> Result<SceneCommitStatus> {
    commit_scene_with_layout_at_time_with_policy(
        state, scene, layout, message, now_millis, false, None, None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn commit_scene_with_layout_at_time_with_policy(
    state: &AppState,
    scene: &Scene,
    layout: crate::protocol::LayoutSettings,
    message: Option<String>,
    now_millis: u64,
    idle_only: bool,
    transition_ms: Option<u32>,
    selected_sources: Option<&SourceSelection>,
) -> Result<SceneCommitStatus> {
    // An unreadable background must DEGRADE, never kill the commit: failing here
    // took the whole preview down with it (every builtin .webp background before
    // webp decode support — the app sat on "Waiting for the app to commit its
    // scene" forever). The compositor already renders a placeholder + message
    // for undecodable images, and recording start keeps its own strict
    // validate_scene_background gate.
    if let Err(background_warning) = validate_scene_background(scene) {
        tracing::warn!(
            "Committing scene with unreadable background (degraded render): {background_warning}"
        );
    }

    // One authority owns the entire commit edge. Without this guard, two
    // commands can both read the same compositor revision, publish different
    // scenes with that revision, and leave state/event consumers disagreeing
    // about which scene actually won.
    let _commit = state.scene_commit.lock().await;

    if idle_only && state.recording.lock().await.is_some() {
        return Err(IdleSceneReloadSuperseded.into());
    }
    // Plan 258 S3: the camera's background is per camera (D3), so a commit
    // reaches the live camera's stage now, before the compositor draws the new
    // scene: the camera the scene shows, and the one it is made for, which a
    // scene without a camera only names. Each gets its own background; the
    // layout may still be the one of the camera before a cut.
    let shown = crate::compositor::scene_camera_id(scene);
    let selected = selected_sources.and_then(|sources| sources.camera_id.clone());
    let hidden = selected.filter(|selected| Some(selected) != shown.as_ref());
    for camera_id in shown.into_iter().chain(hidden) {
        crate::preview_camera::renew_camera_background(state, &camera_id, &layout).await;
    }

    {
        let mut guard = state.scene.lock().await;
        *guard = scene.clone();
    }

    let (current_revision, active_screen) = {
        let compositor = state.compositor.lock().await;
        (compositor.status.scene_revision, compositor.active_screen())
    };
    let revision = next_scene_revision(current_revision, now_millis);
    // Make the otherwise tiny allocation/update gap deterministic in the
    // concurrent-commit regression. Production has no artificial yield.
    #[cfg(test)]
    tokio::task::yield_now().await;
    let committed_layout = layout.clone();
    let compositor_params = CompositorSceneUpdateParams {
        revision,
        scene: Some(scene.clone()),
        layout,
        active_screen,
        transition_ms,
    };
    let compositor_status = if let Some(selected_sources) = selected_sources {
        crate::compositor::update_compositor_scene_with_selected_sources(
            state,
            compositor_params,
            selected_sources,
        )
        .await
    } else {
        update_compositor_scene(state, compositor_params).await
    };
    // Install selected visual intent inside the same scene commit fence, and
    // only when the latest primary config supplied it. Generic scene edits
    // must not infer source selection from their visible composition.
    if let Some(selected_sources) = selected_sources {
        let recording = state.recording.lock().await;
        if let Some(active) = recording.as_ref().filter(|active| !active.stop_requested)
            && let Some(sources) = state
                .live_source_switch
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .commit_visual_selection(&active.session_id, selected_sources)
        {
            state.emit_event("session.sources.changed", sources);
        }
    }
    crate::recording::note_live_sources_in_voice_take(state, scene, &committed_layout).await;
    state.emit_event("scene.changed", scene);
    let mode = if state.recording.lock().await.is_some() {
        "hot"
    } else {
        "idle"
    };
    // Drop the commit fence before starting the preview compositor. The
    // worker uses a dedicated runtime and must not wait on this lock.
    drop(_commit);
    // Idle portal ScreenOnly used to leave the compositor Stopped, so the
    // Electron BMP surface kept painting synthetic pixels after PipeWire
    // frames arrived. Start the CPU preview compositor for portal scenes
    // only — every idle commit must not spawn the worker.
    let compositor_status = if mode == "idle" {
        crate::preview_surface::ensure_preview_compositor_after_scene_commit(state, scene).await;
        crate::compositor::compositor_status(state).await
    } else {
        compositor_status
    };
    Ok(SceneCommitStatus {
        applied: true,
        mode: mode.to_string(),
        scene_revision: revision,
        scene: scene.clone(),
        compositor_status,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{LayoutSettings, PreviewScreenSourceKind, SourceSelection};
    use crate::storage::Database;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::{Barrier, broadcast};

    fn test_state() -> AppState {
        let (events, _) = broadcast::channel(16);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            Database::open_in_memory_for_tests(),
        )
    }

    #[tokio::test]
    async fn hidden_roles_are_atomic_in_live_commit_and_selected_ids_survive() {
        let state = test_state();
        let mut events = state.events.subscribe();
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("hidden"));
        let mut params = config(LayoutPreset::ScreenCamera, true, true);
        params.layout.source_visibility = crate::protocol::SourceVisibility {
            camera: false,
            capture: false,
        };
        state
            .live_source_switch
            .lock()
            .unwrap()
            .start("hidden".into(), params.sources.clone());
        let status = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: params.clone(),
            },
        )
        .await
        .unwrap();
        assert!(status.applied);
        assert!(status.scene.sources.iter().all(|source| !source.visible));
        assert!(
            status
                .compositor_status
                .scene_sources
                .iter()
                .all(|source| !source.visible)
        );
        assert_eq!(
            status
                .compositor_status
                .scene_layout
                .as_ref()
                .unwrap()
                .source_visibility,
            params.layout.source_visibility
        );
        let selected = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("hidden")
            .unwrap();
        assert_eq!(selected.confirmed, params.sources);
        assert_eq!(selected.source_revision, 0);
        let mut publications = 0;
        while let Ok(event) = events.try_recv() {
            if event.event == "scene.changed" {
                let scene: Scene = serde_json::from_value(event.payload).unwrap();
                assert!(
                    scene.sources.iter().all(|source| !source.visible),
                    "no all-visible intermediate scene"
                );
                publications += 1;
            }
        }
        assert_eq!(publications, 1);
        let mut acknowledged = status.scene;
        acknowledged
            .sources
            .iter_mut()
            .find(|source| source.kind == crate::protocol::SceneSourceKind::Camera)
            .unwrap()
            .visible = true;
        let shown = commit_scene_with_current_layout(&state, &acknowledged)
            .await
            .unwrap();
        assert_eq!(
            shown
                .compositor_status
                .scene_layout
                .unwrap()
                .source_visibility,
            crate::protocol::SourceVisibility {
                camera: true,
                capture: false
            }
        );
        assert_eq!(
            state
                .live_source_switch
                .lock()
                .unwrap()
                .snapshot("hidden")
                .unwrap()
                .confirmed,
            params.sources
        );
    }

    #[tokio::test]
    async fn generic_scene_edits_preserve_inactive_selected_sources() {
        let state = test_state();
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("selected"));
        let selected = sources(true, true);
        state
            .live_source_switch
            .lock()
            .unwrap()
            .start("selected".into(), selected.clone());
        let params = config(LayoutPreset::CameraOnly, true, true);
        let scene = scene_from_capture_config(params.clone());
        assert!(!scene.sources.iter().any(
            |source| source.visible && source.kind == crate::protocol::SceneSourceKind::Screen
        ));
        commit_scene_with_layout(&state, &scene, params.layout, None)
            .await
            .unwrap();
        let snapshot = crate::live_source_switch::get(&state, "selected")
            .await
            .unwrap();
        assert_eq!(
            snapshot.confirmed, selected,
            "composition retirement is not a selected-source intent"
        );
        assert_eq!(snapshot.source_revision, 0);
        let mut hidden = scene.clone();
        for source in &mut hidden.sources {
            source.visible = false;
        }
        hidden.sources.reverse();
        commit_scene_with_current_layout(&state, &hidden)
            .await
            .unwrap();
        let after = crate::live_source_switch::get(&state, "selected")
            .await
            .unwrap();
        assert_eq!(after.confirmed, selected);
        assert_eq!(after.source_revision, 0);
        // Producer health remains truthful even though selection survives.
        assert!(snapshot.health.iter().any(|health| health.kind
            == crate::live_source_switch::SourceKind::Capture
            && health.health == crate::live_source_switch::SourceHealth::Unavailable));
    }

    /// Plan 215 D1: a source moved while a session runs lands "hot" through
    /// the same commit a live preset swap rides. The compositor's installed
    /// scene carries the new box, and the session is untouched: the same
    /// session id, no stop, and the same compositor run (no restart).
    #[tokio::test]
    async fn transform_commit_mid_session_lands_hot_without_touching_the_session() {
        let state = test_state();
        let params = config(LayoutPreset::ScreenCamera, true, true);
        let scene = scene_from_capture_config(params.clone());
        commit_scene_with_layout(&state, &scene, params.layout, None)
            .await
            .unwrap();
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("live-move"));
        let (revision_before, run_before) = {
            let compositor = state.compositor.lock().await;
            (
                compositor.status.scene_revision,
                compositor.status.run_id.clone(),
            )
        };

        let moved = {
            let mut guard = state.scene.lock().await;
            crate::scene::update_source_transform(
                &mut guard,
                crate::protocol::SceneTransformUpdateParams {
                    source_id: "source:camera".to_string(),
                    transform: crate::protocol::SceneTransformPatch {
                        x: Some(0.1),
                        y: Some(0.2),
                        width: Some(0.3),
                        height: Some(0.3),
                        crop_left: None,
                        crop_top: None,
                        crop_right: None,
                        crop_bottom: None,
                    },
                    snap: crate::protocol::SceneTransformSnap::None,
                },
            )
            .unwrap()
        };
        let status = commit_scene_with_current_layout(&state, &moved)
            .await
            .expect("a move commits while the session runs");
        assert!(status.applied);
        assert_eq!(status.mode, "hot");
        assert!(status.scene_revision > revision_before.unwrap_or(0));

        let camera = status
            .compositor_status
            .scene_sources
            .iter()
            .find(|source| source.id == "source:camera")
            .expect("the camera is installed");
        for (actual, expected) in [
            (camera.transform.x, 0.1),
            (camera.transform.y, 0.2),
            (camera.transform.width, 0.3),
            (camera.transform.height, 0.3),
        ] {
            assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
        }
        {
            let compositor = state.compositor.lock().await;
            assert_eq!(
                compositor.status.scene_revision,
                Some(status.scene_revision)
            );
            assert_eq!(
                compositor.status.run_id, run_before,
                "no compositor restart"
            );
        }
        let recording = state.recording.lock().await;
        let active = recording.as_ref().expect("the session is still running");
        assert_eq!(active.session_id, "live-move");
        assert!(!active.stop_requested);
    }

    #[tokio::test]
    async fn primary_selected_intent_is_latest_owned_and_atomic_with_the_scene_commit() {
        use std::future::Future;
        use std::task::{Context, Waker};
        let state = test_state();
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("selected"));
        let initial = sources(true, true);
        state
            .live_source_switch
            .lock()
            .unwrap()
            .start("selected".into(), initial.clone());
        let mut params = config(LayoutPreset::ScreenOnly, false, true);
        params.sources.microphone_id = None; // stale layout copy, independent mic owner
        let scene = scene_from_capture_config(params.clone());
        let intent = begin_layout_intent(&state, Some(1), required_scene_sources(&scene))
            .await
            .unwrap();
        let scene_guard = state.scene_commit.lock().await;
        let mut commit = std::pin::pin!(commit_scene_for_intent(
            &state, intent, &scene, &params, None
        ));
        let mut context = Context::from_waker(Waker::noop());
        assert!(commit.as_mut().poll(&mut context).is_pending());
        assert_eq!(
            state
                .live_source_switch
                .lock()
                .unwrap()
                .snapshot("selected")
                .unwrap()
                .confirmed,
            initial
        );
        // While config waits for composition, microphone admission/receipt is
        // independent. The final visual commit must preserve its newer ID.
        {
            let mut owner = state.live_source_switch.lock().unwrap();
            owner.enable_microphone();
            let mic = crate::live_source_switch::SourceSwitchParams {
                session_id: "selected".into(),
                request_id: "new-mic".into(),
                expected_source_revision: 0,
                kind: crate::live_source_switch::SourceKind::Microphone,
                device_id: Some("microphone:new".into()),
                protected_overlay_window_ids: vec![],
                camera: None,
            };
            owner.admit(&mic).unwrap();
            owner.commit_microphone(&mic).unwrap();
        }
        drop(scene_guard);
        commit.await.unwrap();
        let committed = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("selected")
            .unwrap();
        assert!(
            committed.confirmed.camera_id.is_none(),
            "explicit Off is selection intent"
        );
        assert_eq!(committed.confirmed.screen_id, params.sources.screen_id);
        assert_eq!(
            committed.confirmed.microphone_id.as_deref(),
            Some("microphone:new")
        );
        assert_eq!(committed.source_revision, 2);
        assert_eq!(state.scene.lock().await.clone(), scene);
        begin_layout_intent(&state, Some(2), required_scene_sources(&scene))
            .await
            .unwrap();
        let stale = config(LayoutPreset::CameraOnly, true, true);
        assert!(
            commit_scene_for_intent(
                &state,
                intent,
                &scene_from_capture_config(stale.clone()),
                &stale,
                None
            )
            .await
            .is_err()
        );
        let after = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("selected")
            .unwrap();
        assert_eq!(after.confirmed, committed.confirmed);
        assert_eq!(after.source_revision, committed.source_revision);
        // Rejected config cannot claim source intent or change its revision.
        assert!(
            apply_layout_live(
                &state,
                SceneLayoutApplyParams {
                    intent_id: Some(3),
                    simulcast_leg: false,
                    retain_screen: None,
                    vertical_leg_screen: None,
                    config: config(LayoutPreset::CameraOnly, false, true)
                }
            )
            .await
            .is_err()
        );
        let after = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("selected")
            .unwrap();
        assert_eq!(after.confirmed, committed.confirmed);
        assert_eq!(after.source_revision, committed.source_revision);
    }

    async fn retain_screen_fixture(
        live: bool,
        running_screen: bool,
    ) -> (AppState, SceneConfigParams) {
        let state = test_state();
        if live {
            *state.recording.lock().await =
                Some(crate::recording::test_active_recording_stub("retain"));
        }
        let mut params = config(LayoutPreset::CameraOnly, true, true);
        let video = params.video.as_mut().unwrap();
        video.width = 64;
        video.height = 36;
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            params.sources.camera_id.as_deref().unwrap(),
            &params.layout,
            video,
        )
        .await;
        if running_screen {
            crate::preview_screen::test_install_live_screen_generation(
                &state,
                params.sources.screen_id.as_deref().unwrap(),
                1,
                1,
                video,
            )
            .await;
        }
        if live {
            state
                .live_source_switch
                .lock()
                .unwrap()
                .start("retain".into(), params.sources.clone());
        }
        (state, params)
    }

    async fn apply_retain_screen_fixture(
        state: &AppState,
        config: SceneConfigParams,
        live: bool,
        intent_id: u64,
        retain_screen: Option<bool>,
    ) -> LiveLayoutApplyStatus {
        let request = SceneLayoutApplyParams {
            intent_id: Some(intent_id),
            simulcast_leg: false,
            retain_screen,
            vertical_leg_screen: None,
            config,
        };
        if live {
            apply_layout_live(state, request).await
        } else {
            apply_layout_preview(state, request).await
        }
        .unwrap()
    }

    #[tokio::test]
    async fn retain_screen_preserves_capture_and_a_later_unflagged_commit_retires_it() {
        for live in [false, true] {
            let (state, params) = retain_screen_fixture(live, true).await;
            let before = crate::preview_screen::preview_screen_frame_source(&state)
                .await
                .unwrap();
            let applied =
                apply_retain_screen_fixture(&state, params.clone(), live, 1, Some(true)).await;
            assert!(applied.applied);
            assert!(
                !required_scene_sources(&applied.scene).screen,
                "retention must not change composition"
            );
            assert!(state.layout_intents.lock().await.latest_needs_screen);
            // Even an already queued retirement cannot cross this intent's fence.
            retire_unused_sources_after_commit(&state, 1, required_scene_sources(&applied.scene))
                .await;
            assert_eq!(
                crate::preview_screen::preview_screen_frame_source(&state)
                    .await
                    .unwrap()
                    .generation(),
                before.generation()
            );
            apply_retain_screen_fixture(&state, params, live, 2, None).await;
            assert!(!state.layout_intents.lock().await.latest_needs_screen);
            assert!(
                crate::preview_screen::preview_screen_frame_source(&state)
                    .await
                    .is_none()
            );
            crate::preview_camera::stop_preview_camera(&state).await;
        }
    }

    /// Review fix (plan 231 D18): a scene that shows no screen keeps the
    /// capture running; changing the camera must not retire it. A capture
    /// change is not a camera change and keeps the old retirement.
    #[tokio::test]
    async fn an_idle_camera_change_keeps_the_screen_a_scene_retains() {
        let (state, params) = retain_screen_fixture(false, true).await;
        let before = crate::preview_screen::preview_screen_frame_source(&state)
            .await
            .unwrap();
        apply_retain_screen_fixture(&state, params.clone(), false, 1, Some(true)).await;
        let mut next = params.clone();
        next.sources.camera_id = Some("camera:avfoundation-native:1".into());
        let video = next.video.clone().unwrap();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:avfoundation-native:1",
            &next.layout,
            &video,
        )
        .await;
        assert!(camera_change_keeps_screen(&state, &next.sources).await);
        let applied = apply_source_device_switch_live(&state, next).await.unwrap();
        assert!(applied.applied);
        assert!(state.layout_intents.lock().await.latest_needs_screen);
        assert_eq!(
            crate::preview_screen::preview_screen_frame_source(&state)
                .await
                .unwrap()
                .generation(),
            before.generation(),
            "the kept capture is the same capture, never restarted"
        );
        // The same camera, or another screen, is not a camera change.
        let mut same = params.clone();
        same.sources.camera_id = Some("camera:avfoundation-native:1".into());
        assert!(!camera_change_keeps_screen(&state, &same.sources).await);
        let mut other_screen = params;
        other_screen.sources.screen_id = Some("screen:screencapturekit:2".into());
        assert!(!camera_change_keeps_screen(&state, &other_screen.sources).await);
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn retain_screen_absent_keeps_existing_retirement_behavior() {
        for live in [false, true] {
            let (state, params) = retain_screen_fixture(live, true).await;
            apply_retain_screen_fixture(&state, params, live, 1, None).await;
            assert!(
                crate::preview_screen::preview_screen_frame_source(&state)
                    .await
                    .is_none()
            );
            crate::preview_camera::stop_preview_camera(&state).await;
        }
    }

    #[tokio::test]
    async fn retain_screen_without_a_running_screen_never_starts_one() {
        for live in [false, true] {
            let (state, params) = retain_screen_fixture(live, false).await;
            let before = crate::preview_screen::preview_screen_status(&state).await;
            let applied = apply_retain_screen_fixture(&state, params, live, 1, Some(true)).await;
            assert!(applied.applied);
            assert_ne!(
                applied.mode, "warm",
                "retention cannot enter screen warm start"
            );
            assert!(
                crate::preview_screen::preview_screen_frame_source(&state)
                    .await
                    .is_none()
            );
            assert_eq!(
                serde_json::to_value(crate::preview_screen::preview_screen_status(&state).await)
                    .unwrap(),
                serde_json::to_value(before).unwrap()
            );
            crate::preview_camera::stop_preview_camera(&state).await;
        }
    }

    // Plan 231 D4: a scene that shows Camera only on the program and its
    // screen on the vertical leg still needs that screen.
    #[test]
    fn vertical_leg_screen_demands_the_selected_screen_only() {
        let params = config(LayoutPreset::CameraOnly, true, true);
        let scene = scene_from_capture_config(params.clone());
        assert!(!required_scene_sources(&scene).screen);
        let leg = ScreenDemand {
            retain: false,
            vertical_leg: true,
        };
        let needs = transaction_source_needs(&scene, &params.sources, leg);
        assert!(needs.screen && needs.camera);
        assert_eq!(
            transaction_source_needs(&scene, &params.sources, ScreenDemand::default()),
            required_scene_sources(&scene)
        );
        // Retention alone never makes the screen needed.
        let retain = ScreenDemand {
            retain: true,
            vertical_leg: false,
        };
        assert!(!transaction_source_needs(&scene, &params.sources, retain).screen);
        // No selected screen: the leg has nothing to ask for.
        let mut none = params.sources.clone();
        none.screen_id = None;
        none.window_id = None;
        assert!(!transaction_source_needs(&scene, &none, leg).screen);
    }

    #[tokio::test]
    async fn vertical_leg_screen_keeps_the_running_selected_screen_through_retirement() {
        let (state, params) = retain_screen_fixture(true, true).await;
        let before = crate::preview_screen::preview_screen_frame_source(&state)
            .await
            .unwrap();
        let applied = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: Some(true),
                config: params,
            },
        )
        .await
        .unwrap();
        assert!(applied.applied);
        assert_eq!(applied.mode, "hot", "the running selected screen is ready");
        assert!(
            !required_scene_sources(&applied.scene).screen,
            "the program still composes no screen"
        );
        assert!(state.layout_intents.lock().await.latest_needs_screen);
        retire_unused_sources_after_commit(&state, 1, required_scene_sources(&applied.scene)).await;
        assert_eq!(
            crate::preview_screen::preview_screen_frame_source(&state)
                .await
                .unwrap()
                .generation(),
            before.generation()
        );
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    #[test]
    fn vertical_leg_screen_wire_contract_accepts_only_true() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/scene-layout-retention.json"
        ))
        .unwrap();
        let wire = fixture["verticalLeg"].clone();
        let request: SceneLayoutApplyParams = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(request.vertical_leg_screen, Some(true));
        assert_eq!(request.retain_screen, None);
        let encoded = serde_json::to_value(request).unwrap();
        assert_eq!(
            encoded.get("verticalLegScreen"),
            wire.get("verticalLegScreen")
        );
        let legacy: SceneLayoutApplyParams =
            serde_json::from_value(fixture["legacy"].clone()).unwrap();
        assert_eq!(legacy.vertical_leg_screen, None);
        assert!(
            serde_json::to_value(legacy)
                .unwrap()
                .get("verticalLegScreen")
                .is_none()
        );
        for value in [
            serde_json::json!(false),
            serde_json::Value::Null,
            serde_json::json!("true"),
        ] {
            let mut wire = fixture["legacy"].clone();
            wire["verticalLegScreen"] = value;
            assert!(serde_json::from_value::<SceneLayoutApplyParams>(wire).is_err());
        }
    }

    #[test]
    fn retain_screen_wire_contract_omits_absence_and_accepts_only_true() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/scene-layout-retention.json"
        ))
        .unwrap();
        for key in ["legacy", "retain"] {
            let wire = fixture[key].clone();
            let request: SceneLayoutApplyParams = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(
                request.retain_screen,
                if key == "retain" { Some(true) } else { None }
            );
            let encoded = serde_json::to_value(request).unwrap();
            assert_eq!(encoded.get("retainScreen"), wire.get("retainScreen"));
        }
        for value in [
            serde_json::json!(false),
            serde_json::Value::Null,
            serde_json::json!("true"),
        ] {
            let mut wire = fixture["legacy"].clone();
            wire["retainScreen"] = value;
            assert!(serde_json::from_value::<SceneLayoutApplyParams>(wire).is_err());
        }
    }

    #[tokio::test]
    async fn source_iso_layout_retirement_preserves_hidden_capture_until_role_retirement() {
        for preset in [LayoutPreset::CameraOnly, LayoutPreset::ScreenOnly] {
            let state = test_state();
            *state.recording.lock().await =
                Some(crate::recording::test_active_recording_stub("iso"));
            let mut params = config(preset.clone(), true, true);
            let video = params.video.as_mut().unwrap();
            video.width = 64;
            video.height = 36;
            crate::preview_camera::test_install_live_camera_for_layout(
                &state,
                params.sources.camera_id.as_deref().unwrap(),
                &params.layout,
                video,
            )
            .await;
            crate::preview_screen::test_install_live_screen_generation(
                &state,
                params.sources.screen_id.as_deref().unwrap(),
                1,
                1,
                video,
            )
            .await;
            state
                .live_source_switch
                .lock()
                .unwrap()
                .start("iso".into(), params.sources.clone());
            let stores = crate::compositor::test_install_source_iso_frame_stores(&state).await;
            let camera_before = crate::preview_camera::preview_camera_frame_source(&state)
                .await
                .unwrap();
            let screen_before = crate::preview_screen::preview_screen_frame_source(&state)
                .await
                .unwrap();
            let applied = apply_layout_live(
                &state,
                SceneLayoutApplyParams {
                    intent_id: Some(1),
                    simulcast_leg: false,
                    retain_screen: None,
                    vertical_leg_screen: None,
                    config: params,
                },
            )
            .await
            .unwrap();
            assert!(applied.applied);
            // Exercise an already queued camera retirement after its grace too.
            retire_unused_camera_after_grace(&state, 1).await;
            crate::preview_camera::test_publish_camera_pixels(
                &state,
                77,
                [1, 2, 3, 255],
                std::time::Instant::now(),
            )
            .await;
            crate::preview_screen::test_publish_screen_pixels(
                &state,
                88,
                [3, 2, 1, 255],
                std::time::Instant::now(),
            )
            .await;
            let camera = crate::preview_camera::preview_camera_frame_source(&state)
                .await
                .unwrap();
            let screen = crate::preview_screen::preview_screen_frame_source(&state)
                .await
                .unwrap();
            assert_eq!(camera.generation(), camera_before.generation());
            assert_eq!(screen.generation(), screen_before.generation());
            assert_eq!(camera.latest_frame_blocking().unwrap().0.sequence, 77);
            assert_eq!(screen.latest_frame_blocking().unwrap().sequence, 88);

            let needs = required_scene_sources(&applied.scene);
            if preset == LayoutPreset::CameraOnly {
                stores
                    .batches
                    .retire(crate::compositor::source_iso_batch::SCREEN, None);
                retire_unused_sources_after_commit(&state, 1, needs).await;
                assert!(
                    crate::preview_screen::preview_screen_frame_source(&state)
                        .await
                        .is_none()
                );
            } else {
                stores
                    .batches
                    .retire(crate::compositor::source_iso_batch::CAMERA, None);
                retire_unused_camera_after_grace(&state, 1).await;
                assert!(
                    crate::preview_camera::preview_camera_frame_source(&state)
                        .await
                        .is_none()
                );
            }
            crate::preview_camera::stop_preview_camera(&state).await;
            crate::preview_screen::stop_preview_screen(&state).await;
        }
    }

    /// 2026-11-03, smoke:smart-scenes `hide`: the renderer stops the preview
    /// camera because its app scene shows none, while the record+stream take
    /// armed with Separate source recordings composes that camera into its
    /// Camera file every tick. The client's stop is refused while the take's
    /// Camera member is live, and goes through once that member retired.
    #[tokio::test]
    async fn a_client_camera_stop_is_refused_while_a_source_take_records_the_camera() {
        let state = test_state();
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub("iso"));
        // The program scene is screen-only (an app scene); the take's selection
        // still names the camera, which only the Camera file composes.
        let mut params = config(LayoutPreset::ScreenOnly, true, true);
        params.video.as_mut().unwrap().width = 64;
        params.video.as_mut().unwrap().height = 36;
        let video = params.video.as_ref().unwrap();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            params.sources.camera_id.as_deref().unwrap(),
            &params.layout,
            video,
        )
        .await;
        let stores = crate::compositor::test_install_source_iso_frame_stores(&state).await;
        let scene = scene_from_capture_config(params.clone());
        assert!(
            !required_scene_sources(&scene).camera,
            "the program scene must not show the camera"
        );
        crate::compositor::update_compositor_scene_with_selected_sources(
            &state,
            CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene),
                layout: params.layout.clone(),
                active_screen: None,
                transition_ms: None,
            },
            &params.sources,
        )
        .await;
        assert!(crate::preview_camera::source_take_records_camera(&state).await);

        let status = crate::preview_camera::stop_preview_camera_from_client(&state).await;
        assert_eq!(
            status.message.as_deref(),
            Some(crate::preview_camera::CAMERA_STOP_REFUSED_BY_SOURCE_TAKE_MESSAGE)
        );
        assert!(
            crate::preview_camera::preview_camera_frame_source(&state)
                .await
                .is_some(),
            "the camera the Camera file records must keep capturing"
        );

        // The Camera file ended (shed, or its source removed): the stop lands.
        stores
            .batches
            .retire(crate::compositor::source_iso_batch::CAMERA, None);
        assert!(!crate::preview_camera::source_take_records_camera(&state).await);
        crate::preview_camera::stop_preview_camera_from_client(&state).await;
        assert!(
            crate::preview_camera::preview_camera_frame_source(&state)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn source_iso_retirement_rechecks_demand_after_startup_admission_wait() {
        for preset in [LayoutPreset::CameraOnly, LayoutPreset::ScreenOnly] {
            let state = test_state();
            let mut params = config(preset.clone(), true, true);
            params.video.as_mut().unwrap().width = 64;
            params.video.as_mut().unwrap().height = 36;
            let video = params.video.as_ref().unwrap();
            crate::preview_camera::test_install_live_camera_for_layout(
                &state,
                params.sources.camera_id.as_deref().unwrap(),
                &params.layout,
                video,
            )
            .await;
            crate::preview_screen::test_install_live_screen_generation(
                &state,
                params.sources.screen_id.as_deref().unwrap(),
                1,
                1,
                video,
            )
            .await;
            let scene = scene_from_capture_config(params.clone());
            let needs = required_scene_sources(&scene);
            let intent = begin_layout_intent(&state, Some(1), needs).await.unwrap();
            crate::compositor::update_compositor_scene_with_selected_sources(
                &state,
                CompositorSceneUpdateParams {
                    revision: 1,
                    scene: Some(scene),
                    layout: params.layout,
                    active_screen: None,
                    transition_ms: None,
                },
                &params.sources,
            )
            .await;
            let startup = state.session_start_source_transition_fence.lock().await;
            let retirement = async {
                if preset == LayoutPreset::CameraOnly {
                    retire_unused_sources_after_commit(&state, intent, needs).await;
                } else {
                    retire_unused_camera_after_grace(&state, intent).await;
                }
            };
            tokio::pin!(retirement);
            assert!(
                futures_util::poll!(retirement.as_mut()).is_pending(),
                "retirement waits for startup admission"
            );
            let stores = crate::compositor::test_install_source_iso_frame_stores(&state).await;
            drop(startup);
            tokio::time::timeout(Duration::from_secs(1), retirement)
                .await
                .unwrap();
            assert!(
                crate::preview_camera::preview_camera_frame_source(&state)
                    .await
                    .is_some()
            );
            assert!(
                crate::preview_screen::preview_screen_frame_source(&state)
                    .await
                    .is_some()
            );
            stores
                .batches
                .retire(crate::compositor::source_iso_batch::CAMERA, None);
            stores
                .batches
                .retire(crate::compositor::source_iso_batch::SCREEN, None);
            crate::preview_camera::stop_preview_camera(&state).await;
            crate::preview_screen::stop_preview_screen(&state).await;
        }
    }

    #[tokio::test]
    async fn source_iso_terminal_reconciliation_releases_only_retired_hidden_roles() {
        for preset in [LayoutPreset::CameraOnly, LayoutPreset::ScreenOnly] {
            let (state, stores) = iso_reconciliation_fixture(preset.clone()).await;
            reconcile_source_iso_capture_demand(&state).await;
            assert_capture_roles(&state, true, true).await;
            stores
                .batches
                .retire(crate::compositor::source_iso_batch::SCREEN, None);
            stores
                .batches
                .retire(crate::compositor::source_iso_batch::CAMERA, None);
            // The real Stop invalidates the old intent without rewriting its
            // stored needs. Terminal cleanup must still release hidden capture.
            state.invalidate_layout_source_work();
            reconcile_source_iso_capture_demand(&state).await;
            assert_capture_roles(
                &state,
                preset == LayoutPreset::CameraOnly,
                preset == LayoutPreset::ScreenOnly,
            )
            .await;
            crate::preview_camera::stop_preview_camera(&state).await;
            crate::preview_screen::stop_preview_screen(&state).await;
        }
    }

    #[tokio::test]
    async fn source_iso_terminal_reconciliation_preserves_pending_auxiliary_and_stream_consumers() {
        let (state, stores) = iso_reconciliation_fixture(LayoutPreset::CameraOnly).await;
        stores
            .batches
            .retire(crate::compositor::source_iso_batch::SCREEN, None);
        let needs = SceneSourceNeeds {
            camera: true,
            screen: true,
        };
        begin_layout_intent(&state, Some(2), needs).await.unwrap();
        reconcile_source_iso_capture_demand(&state).await;
        assert_capture_roles(&state, true, true).await;
        state.invalidate_layout_source_work();
        let auxiliary = config(LayoutPreset::VerticalScreenOnly, false, true);
        crate::compositor::update_compositor_simulcast_scene(
            &state,
            CompositorSceneUpdateParams {
                revision: 2,
                scene: Some(scene_from_capture_config(auxiliary.clone())),
                layout: auxiliary.layout,
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
        reconcile_source_iso_capture_demand(&state).await;
        assert_capture_roles(&state, true, true).await;
        crate::compositor::clear_compositor_simulcast_scene(&state).await;
        let key = crate::source_registry::SourceKey::screen("screen:screencapturekit:1");
        state.source_registry.lock().await.acquire(
            key.clone(),
            crate::source_registry::SourceConsumerReason::Streaming,
        );
        reconcile_source_iso_capture_demand(&state).await;
        assert_capture_roles(&state, true, true).await;
        state.source_registry.lock().await.release(
            &key,
            &crate::source_registry::SourceConsumerReason::Streaming,
        );
        reconcile_source_iso_capture_demand(&state).await;
        assert_capture_roles(&state, true, false).await;
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn source_iso_terminal_reconciliation_rechecks_new_take_after_startup_wait() {
        let (state, retired) = iso_reconciliation_fixture(LayoutPreset::ScreenOnly).await;
        retired
            .batches
            .retire(crate::compositor::source_iso_batch::CAMERA, None);
        state.invalidate_layout_source_work();
        let startup = state.session_start_source_transition_fence.lock().await;
        let cleanup = reconcile_source_iso_capture_demand(&state);
        tokio::pin!(cleanup);
        assert!(futures_util::poll!(cleanup.as_mut()).is_pending());
        let next_take = crate::compositor::test_install_source_iso_frame_stores(&state).await;
        drop(startup);
        tokio::time::timeout(Duration::from_secs(1), cleanup)
            .await
            .unwrap();
        assert_capture_roles(&state, true, true).await;
        next_take
            .batches
            .retire(crate::compositor::source_iso_batch::CAMERA, None);
        reconcile_source_iso_capture_demand(&state).await;
        assert_capture_roles(&state, false, true).await;
        crate::preview_screen::stop_preview_screen(&state).await;
    }

    async fn iso_reconciliation_fixture(
        preset: LayoutPreset,
    ) -> (AppState, crate::compositor::CompositorSourceIsoFrameStores) {
        let state = test_state();
        let mut params = config(preset, true, true);
        params.video.as_mut().unwrap().width = 64;
        params.video.as_mut().unwrap().height = 36;
        let video = params.video.as_ref().unwrap();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            params.sources.camera_id.as_deref().unwrap(),
            &params.layout,
            video,
        )
        .await;
        crate::preview_screen::test_install_live_screen_generation(
            &state,
            params.sources.screen_id.as_deref().unwrap(),
            1,
            1,
            video,
        )
        .await;
        let scene = scene_from_capture_config(params.clone());
        begin_layout_intent(&state, Some(1), required_scene_sources(&scene))
            .await
            .unwrap();
        crate::compositor::update_compositor_scene_with_selected_sources(
            &state,
            CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene),
                layout: params.layout,
                active_screen: None,
                transition_ms: None,
            },
            &params.sources,
        )
        .await;
        let stores = crate::compositor::test_install_source_iso_frame_stores(&state).await;
        (state, stores)
    }

    async fn assert_capture_roles(state: &AppState, camera: bool, screen: bool) {
        assert_eq!(
            crate::preview_camera::preview_camera_frame_source(state)
                .await
                .is_some(),
            camera,
            "camera capture ownership"
        );
        assert_eq!(
            crate::preview_screen::preview_screen_frame_source(state)
                .await
                .is_some(),
            screen,
            "screen capture ownership"
        );
    }

    #[tokio::test]
    async fn layout_retirement_keeps_selected_sources_but_secondary_edits_do_not_replace_them() {
        let state = test_state();
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("selected"));
        let selected = sources(true, true);
        state
            .live_source_switch
            .lock()
            .unwrap()
            .start("selected".into(), selected.clone());
        let params = config(LayoutPreset::CameraOnly, true, true);
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            selected.camera_id.as_deref().unwrap(),
            &params.layout,
            params.video.as_ref().unwrap(),
        )
        .await;
        let applied = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: params,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            applied
                .scene
                .sources
                .iter()
                .filter(|source| source.visible
                    && source.kind == crate::protocol::SceneSourceKind::Screen)
                .count(),
            0
        );
        let snapshot = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("selected")
            .unwrap();
        assert_eq!(snapshot.confirmed, selected);
        assert_eq!(snapshot.source_revision, 0);
        let mut auxiliary = config(LayoutPreset::VerticalScreenOnly, false, true);
        auxiliary.sources.screen_id = Some("screen:secondary".into());
        apply_simulcast_leg_scene(
            &state,
            &auxiliary,
            scene_from_capture_config(auxiliary.clone()),
            Some(2),
        )
        .await
        .unwrap();
        let after = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("selected")
            .unwrap();
        assert_eq!(after.confirmed, snapshot.confirmed);
        assert_eq!(after.source_revision, snapshot.source_revision);
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn abandoned_live_candidate_cleanup_is_generation_and_latest_intent_fenced() {
        use crate::live_source_switch::{SourceKind, SourceSwitchParams};
        for case in ["stopped", "new-generation", "adopted-by-new-intent"] {
            let state = test_state();
            let layout = crate::protocol::default_layout_settings();
            let video = fallback_video_settings();
            crate::preview_camera::test_install_live_camera_for_layout(
                &state, "camera:B", &layout, &video,
            )
            .await;
            let identity =
                crate::preview_camera::source_identity_locked(&*state.cameras.lock_main().await)
                    .unwrap();
            if case == "new-generation" {
                crate::preview_camera::test_install_live_camera_for_layout(
                    &state, "camera:C", &layout, &video,
                )
                .await;
            }
            if case == "adopted-by-new-intent" {
                let mut intents = state.layout_intents.lock().await;
                intents.latest_intent_id = 2;
                intents.latest_needs_camera = true;
                intents.latest_sources = Some(SourceSelection {
                    cameras: Vec::new(),
                    camera_id: Some("camera:B".into()),
                    screen_id: None,
                    window_id: None,
                    microphone_id: None,
                    test_pattern: false,
                });
            }
            state.invalidate_layout_source_work();
            cleanup_abandoned_source_candidate(
                &state,
                1,
                &SourceSwitchParams {
                    session_id: "stopped-session".into(),
                    request_id: "cancelled".into(),
                    expected_source_revision: 0,
                    kind: SourceKind::Camera,
                    device_id: Some("camera:B".into()),
                    protected_overlay_window_ids: vec![],
                    camera: Some(Default::default()),
                },
                &identity,
            )
            .await;
            let remaining =
                crate::preview_camera::source_identity_locked(&*state.cameras.lock_main().await);
            match case {
                "stopped" => assert!(remaining.is_none()),
                "new-generation" => assert_eq!(remaining.unwrap().0.id, "camera:C"),
                _ => assert_eq!(remaining, Some(identity)),
            }
            crate::preview_camera::stop_preview_camera(&state).await;
        }
    }

    #[tokio::test]
    async fn auxiliary_edit_uses_intent_before_scene_fence_and_cancels_retired_source_honestly() {
        use crate::live_source_switch::{
            SourceKind, SourcePreservation, SourceSwitchParams, SwitchStage,
        };
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let state = test_state();
        let params = config(LayoutPreset::VerticalScreenOnly, false, true);
        let scene = scene_from_capture_config(params.clone());
        let intent_guard = state.layout_intents.lock().await;
        let scene_guard = state.scene_commit.lock().await;
        let mut auxiliary = std::pin::pin!(apply_simulcast_leg_scene(&state, &params, scene, None));
        let mut context = Context::from_waker(Waker::noop());
        assert!(auxiliary.as_mut().poll(&mut context).is_pending());
        drop(scene_guard);
        assert!(auxiliary.as_mut().poll(&mut context).is_pending());
        // The source transaction already owns intent_guard. It must be able
        // to take scene_commit while the auxiliary caller waits for that intent.
        // Reacquiring the fair intent mutex here would queue behind the unpolled
        // auxiliary future and test executor scheduling rather than lock order.
        let source_scene_guard = state
            .scene_commit
            .try_lock()
            .expect("auxiliary did not invert the source fence");
        drop(source_scene_guard);
        drop(intent_guard);
        assert!(matches!(
            auxiliary.as_mut().poll(&mut context),
            Poll::Ready(Ok(_))
        ));

        let request = SourceSwitchParams {
            session_id: "session".into(),
            request_id: "camera-B".into(),
            expected_source_revision: 0,
            kind: SourceKind::Camera,
            device_id: Some("camera:B".into()),
            protected_overlay_window_ids: vec![],
            camera: Some(Default::default()),
        };
        {
            let mut coordinator = state.live_source_switch.lock().unwrap();
            coordinator.start(
                "session".into(),
                SourceSelection {
                    cameras: Vec::new(),
                    camera_id: Some("camera:A".into()),
                    screen_id: None,
                    window_id: None,
                    microphone_id: None,
                    test_pattern: false,
                },
            );
            coordinator.enable_video();
            coordinator.admit(&request).unwrap();
        }
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:B",
            &params.layout,
            &fallback_video_settings(),
        )
        .await;
        let prior_intent = state.latest_layout_intent_id();
        apply_simulcast_leg_scene(
            &state,
            &params,
            scene_from_capture_config(params.clone()),
            None,
        )
        .await
        .unwrap();
        assert!(state.latest_layout_intent_id() > prior_intent);
        let operation = state
            .live_source_switch
            .lock()
            .unwrap()
            .snapshot("session")
            .unwrap()
            .last_operation
            .unwrap();
        assert_eq!(operation.stage, SwitchStage::Cancelled);
        assert_eq!(operation.previous_source, SourcePreservation::Unavailable);
        crate::preview_camera::stop_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn abandoned_screen_stop_admission_does_not_wait_for_native_transition() {
        let state = test_state();
        crate::preview_screen::test_install_live_screen_generation(
            &state,
            "screen:B",
            7,
            3,
            &fallback_video_settings(),
        )
        .await;
        let identity =
            crate::preview_screen::source_identity_locked(&*state.preview_screen.lock().await)
                .unwrap();
        let held_native_transition =
            crate::preview_screen::acquire_preview_screen_transition(&state).await;
        let stop = tokio::time::timeout(
            Duration::from_secs(1),
            crate::preview_screen::stop_abandoned_screen_generation(&state, &identity),
        )
        .await
        .expect("stop admission cannot wait for native close")
        .expect("exact generation admitted");
        assert!(
            crate::preview_screen::source_identity_locked(&*state.preview_screen.lock().await)
                .is_none()
        );
        drop(held_native_transition);
        crate::preview_screen::finish_preview_screen_stop(stop).await;
    }

    struct DropFlag(Arc<AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn vertical_scene_lands_on_the_simulcast_leg_and_never_touches_the_horizontal_program() {
        use crate::protocol::VerticalScreenFraming;
        let state = test_state();
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub(
            "dual-orientation",
        ));
        let portrait = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 1080,
            height: 1920,
            fps: 30,
            bitrate_kbps: 6000,
        };
        let mut armed = config(LayoutPreset::VerticalScreenOnly, true, true);
        armed.video = Some(portrait.clone());
        crate::compositor::update_compositor_simulcast_scene(
            &state,
            crate::protocol::CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene_from_capture_config(armed.clone())),
                layout: armed.layout.clone(),
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;

        // A horizontal switch is in flight: it owns the latest layout intent
        // and recorded that the horizontal program needs only the camera.
        let horizontal = config(LayoutPreset::CameraOnly, true, false);
        let horizontal_needs =
            required_scene_sources(&scene_from_capture_config(horizontal.clone()));
        let horizontal_intent = begin_layout_intent(&state, Some(40), horizontal_needs)
            .await
            .expect("horizontal intent registers");
        let primary_before = {
            let compositor = state.compositor.lock().await;
            (
                compositor.status.scene_layout.clone(),
                compositor.status.scene_revision,
            )
        };

        // The owner's fix mid-stream: whole screen on top, camera below.
        let mut vertical = config(LayoutPreset::VerticalCameraBottom, true, true);
        vertical.video = Some(portrait);
        vertical.layout.vertical_screen_framing = VerticalScreenFraming::Fit;
        let status = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(41),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: vertical,
            },
        )
        .await
        .expect("vertical scene commits to the simulcast leg");
        assert!(status.applied);
        assert_eq!(status.mode, "hot");

        // The leg composes the new scene...
        let leg = crate::compositor::test_compositor_simulcast_layout(&state)
            .await
            .expect("simulcast leg stays armed");
        assert_eq!(leg.layout_preset, LayoutPreset::VerticalCameraBottom);
        assert_eq!(leg.vertical_screen_framing, VerticalScreenFraming::Fit);

        // ...and the horizontal program never noticed: its in-flight intent is
        // still current, its source needs were not overwritten, and its
        // committed layout + revision are untouched.
        ensure_layout_intent_current(&state, horizontal_intent)
            .await
            .expect("the vertical leg must not supersede a horizontal intent");
        {
            let intents = state.layout_intents.lock().await;
            assert_eq!(intents.latest_intent_id, 40);
            assert_eq!(intents.latest_needs_camera, horizontal_needs.camera);
            assert_eq!(intents.latest_needs_screen, horizontal_needs.screen);
        }
        let compositor = state.compositor.lock().await;
        assert_eq!(compositor.status.scene_layout, primary_before.0);
        assert_eq!(compositor.status.scene_revision, primary_before.1);
    }

    #[tokio::test]
    async fn explicit_leg_request_lands_on_the_leg_and_never_on_the_program() {
        use crate::protocol::VerticalScreenFraming;
        let state = test_state();
        let mut vertical = config(LayoutPreset::VerticalCameraBottom, true, true);
        vertical.layout.vertical_screen_framing = VerticalScreenFraming::Fit;
        let leg_request = |config: SceneConfigParams| SceneLayoutApplyParams {
            intent_id: Some(12),
            simulcast_leg: true,
            retain_screen: None,
            vertical_leg_screen: None,
            config,
        };
        let program_before = {
            let compositor = state.compositor.lock().await;
            (
                compositor.status.scene_layout.clone(),
                compositor.status.scene_revision,
            )
        };

        // 1. After Stop (no session): refused, and nothing is committed —
        //    the idle program must never become the portrait leg scene.
        let error = apply_layout_live(&state, leg_request(vertical.clone()))
            .await
            .expect_err("no session, no leg");
        assert!(error.to_string().contains("not live"), "{error}");
        {
            let compositor = state.compositor.lock().await;
            assert_eq!(compositor.status.scene_layout, program_before.0);
            assert_eq!(compositor.status.scene_revision, program_before.1);
        }
        assert_eq!(state.layout_intents.lock().await.latest_intent_id, 0);

        // 2. A session without a vertical leg: refused the same way.
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub(
            "horizontal-only",
        ));
        apply_layout_live(&state, leg_request(vertical.clone()))
            .await
            .expect_err("no leg is armed");
        assert!(
            crate::compositor::test_compositor_simulcast_layout(&state)
                .await
                .is_none()
        );

        // 3. A horizontal scene is never a leg scene.
        crate::compositor::update_compositor_simulcast_scene(
            &state,
            crate::protocol::CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene_from_capture_config(vertical.clone())),
                layout: vertical.layout.clone(),
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
        let error = apply_layout_live(
            &state,
            leg_request(config(LayoutPreset::ScreenCamera, true, true)),
        )
        .await
        .expect_err("horizontal scene on the vertical leg");
        assert!(
            error.to_string().contains("only takes vertical scenes"),
            "{error}"
        );

        // 4. With a running leg: lands on the leg, registers no intent.
        let mut screen_only = config(LayoutPreset::VerticalScreenOnly, true, true);
        screen_only.layout.vertical_screen_framing = VerticalScreenFraming::Fit;
        let status = apply_layout_live(&state, leg_request(screen_only))
            .await
            .expect("leg commit");
        assert_eq!(status.mode, "hot");
        let leg = crate::compositor::test_compositor_simulcast_layout(&state)
            .await
            .expect("leg armed");
        assert_eq!(leg.layout_preset, LayoutPreset::VerticalScreenOnly);
        assert_eq!(leg.vertical_screen_framing, VerticalScreenFraming::Fit);
        assert_eq!(state.layout_intents.lock().await.latest_intent_id, 0);
        let compositor = state.compositor.lock().await;
        assert_eq!(compositor.status.scene_layout, program_before.0);
        assert_eq!(compositor.status.scene_revision, program_before.1);
    }

    #[tokio::test]
    async fn vertical_scene_without_a_simulcast_leg_is_still_refused_mid_session() {
        let state = test_state();
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub(
            "horizontal-only",
        ));
        let error = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(7),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: config(LayoutPreset::VerticalCameraBottom, true, true),
            },
        )
        .await
        .expect_err("no leg matches the requested orientation");
        assert!(
            error.to_string().contains("Stop the session first"),
            "{error}"
        );
        // A refused transaction registers nothing either.
        assert_eq!(state.layout_intents.lock().await.latest_intent_id, 0);
    }

    #[tokio::test]
    async fn geometry_resync_is_inert_while_a_session_is_recording() {
        // The 0.9.53–0.9.57 regression: a hot preset switch mid-recording
        // (inset -> full canvas changes the capture box) force-restarted the
        // camera under the encoder — geometry changed mid-stream, buffers were
        // misread as color garbage, and the take could die. The resync must be
        // a no-op while any capture session owns the pipeline.
        let state = test_state();
        let video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Tutorial1440p30,
            width: 2560,
            height: 1440,
            fps: 30,
            bitrate_kbps: 8000,
        };
        // Installed under a smaller output canvas; the committed scene uses a
        // larger one, so the capture box is genuinely stale. (Capture geometry
        // is layout-invariant — only a canvas change can arm staleness.)
        let mut installed_video = video.clone();
        installed_video.preset = crate::protocol::VideoPreset::Stream1080p60;
        installed_video.width = 1920;
        installed_video.height = 1080;
        let full_layout = {
            let mut layout = default_layout_settings();
            layout.layout_preset = crate::protocol::LayoutPreset::CameraOnly;
            layout
        };
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:avfoundation-native:0",
            &default_layout_settings(),
            &installed_video,
        )
        .await;
        assert!(
            camera_capture_geometry_is_stale(&state, &full_layout, &video).await,
            "the scenario must be a real staleness case for this test to mean anything"
        );
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("mid-session"));

        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(7), needs)
            .await
            .expect("intent must register");
        let params = crate::protocol::SceneConfigParams {
            transition_ms: None,
            sources: sources(true, false),
            layout: full_layout,
            video: Some(video),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        };
        resync_camera_capture_geometry_after_commit(&state, intent_id, &params, needs).await;
        // Give a wrongly-spawned restart time to touch the slot.
        sleep(Duration::from_millis(80)).await;

        let status = preview_camera_status(&state).await;
        assert_eq!(
            status.state,
            crate::protocol::PreviewCameraState::Live,
            "mid-recording resync must never restart the camera"
        );
        assert_eq!(
            status.frames_captured, 42,
            "the live session must be untouched"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn geometry_resync_settles_and_yields_to_a_newer_scene_switch() {
        // Browsing scenes fires one commit per click. An immediate restart per
        // click stacks camera restarts (renegotiation garbage on screen, the
        // device cycling off/on — owner-reported on 0.9.63 scene motion). The
        // resync must wait out the settle window and stand down when a newer
        // intent supersedes it, so only the LAST switch can restart the camera.
        let state = test_state();
        let video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Tutorial1440p30,
            width: 2560,
            height: 1440,
            fps: 30,
            bitrate_kbps: 8000,
        };
        let mut installed_video = video.clone();
        installed_video.preset = crate::protocol::VideoPreset::Stream1080p60;
        installed_video.width = 1920;
        installed_video.height = 1080;
        let full_layout = {
            let mut layout = default_layout_settings();
            layout.layout_preset = crate::protocol::LayoutPreset::CameraOnly;
            layout
        };
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:avfoundation-native:0",
            &default_layout_settings(),
            &installed_video,
        )
        .await;
        assert!(
            camera_capture_geometry_is_stale(&state, &full_layout, &video).await,
            "the scenario must be a real staleness case for this test to mean anything"
        );

        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(7), needs)
            .await
            .expect("intent must register");
        let params = crate::protocol::SceneConfigParams {
            transition_ms: Some(320),
            sources: sources(true, false),
            layout: full_layout,
            video: Some(video),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        };
        resync_camera_capture_geometry_after_commit(&state, intent_id, &params, needs).await;
        // The user clicks another scene before the settle window elapses.
        begin_layout_intent(&state, Some(8), needs)
            .await
            .expect("newer intent must register");
        // Run well past the settle window (paused clock auto-advances).
        sleep(CAMERA_GEOMETRY_RESYNC_SETTLE + Duration::from_secs(1)).await;

        let status = preview_camera_status(&state).await;
        assert_eq!(
            status.state,
            crate::protocol::PreviewCameraState::Live,
            "a superseded resync must never restart the camera"
        );
        assert_eq!(
            status.frames_captured, 42,
            "the live session must be untouched"
        );
    }

    #[tokio::test]
    async fn geometry_resync_start_carries_its_layout_intent_through_camera_admission() {
        let state = test_state();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:avfoundation-native:0",
            &default_layout_settings(),
            &fallback_video_settings(),
        )
        .await;
        begin_layout_intent(
            &state,
            Some(9),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("newer layout intent must register");

        let mut stale_sources = sources(true, false);
        // If delayed resync accidentally re-enters through the public camera
        // command, this unsupported source stops the current camera and
        // publishes Failed. Intent-owned admission rejects it before either
        // mutation, without touching real hardware.
        stale_sources.camera_id = Some("camera:unsupported:stale-resync".to_string());
        let status = start_camera_geometry_resync_for_layout(
            state.clone(),
            PreviewCameraStartParams {
                sources: stale_sources,
                layout: default_layout_settings(),
                video: fallback_video_settings(),
                ffmpeg_path: None,
            },
            8,
        )
        .await;

        assert_eq!(status.state, PreviewCameraState::Live);
        assert_eq!(
            status.camera_id.as_deref(),
            Some("camera:avfoundation-native:0")
        );
        assert_eq!(status.frames_captured, 42);
        let current = preview_camera_status(&state).await;
        assert_eq!(
            current, status,
            "stale resync must leave public camera truth untouched"
        );
    }

    #[tokio::test]
    async fn geometry_resync_waits_for_session_start_publication_before_touching_camera() {
        let state = test_state();
        let installed_video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Stream1080p60,
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 6000,
        };
        let target_video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Tutorial1440p30,
            width: 2560,
            height: 1440,
            fps: 30,
            bitrate_kbps: 8000,
        };
        let target_layout = {
            let mut layout = default_layout_settings();
            layout.layout_preset = crate::protocol::LayoutPreset::CameraOnly;
            layout
        };
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            "camera:avfoundation-native:0",
            &default_layout_settings(),
            &installed_video,
        )
        .await;
        assert!(
            camera_capture_geometry_is_stale(&state, &target_layout, &target_video).await,
            "the test must arm a real geometry resync"
        );

        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(10), needs)
            .await
            .expect("layout intent must register");
        let mut stale_sources = sources(true, false);
        stale_sources.camera_id = Some("camera:unsupported:must-not-start".to_string());

        // Simulate session.start after admission but before it publishes
        // `state.recording`. Without the shared fence, the delayed resync wins
        // this gap and the unsupported source turns the live camera Failed.
        let session_start_fence = state
            .session_start_source_transition_fence
            .clone()
            .lock_owned()
            .await;
        let mut resync = tokio::spawn(run_camera_geometry_resync_after_settle(
            state.clone(),
            PreviewCameraStartParams {
                sources: stale_sources,
                layout: target_layout.clone(),
                video: target_video.clone(),
                ffmpeg_path: None,
            },
            target_layout,
            target_video,
            intent_id,
        ));

        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut resync)
                .await
                .is_err(),
            "geometry resync must wait while session startup owns admission"
        );
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub(
            "starting-session",
        ));
        drop(session_start_fence);
        resync.await.expect("geometry resync task must finish");

        let status = preview_camera_status(&state).await;
        assert_eq!(status.state, PreviewCameraState::Live);
        assert_eq!(
            status.camera_id.as_deref(),
            Some("camera:avfoundation-native:0")
        );
        assert_eq!(status.frames_captured, 42);
    }

    fn sources(camera: bool, screen: bool) -> SourceSelection {
        SourceSelection {
            cameras: Vec::new(),
            screen_id: screen.then(|| "screen:screencapturekit:1".to_string()),
            window_id: None,
            camera_id: camera.then(|| "camera:avfoundation-native:0".to_string()),
            microphone_id: Some("microphone:coreaudio:81".to_string()),
            test_pattern: false,
        }
    }

    fn layout(preset: LayoutPreset) -> LayoutSettings {
        use crate::protocol::{
            CameraCorner, CameraFit, CameraShape, CameraSize, CameraTransformMode,
            SideBySideCameraSide, SideBySideSplit,
        };
        LayoutSettings {
            camera_options: Default::default(),
            layout_preset: preset,
            camera_transform_mode: CameraTransformMode::Preset,
            camera_transform: None,
            camera_corner: CameraCorner::BottomRight,
            camera_size: CameraSize::Medium,
            camera_shape: CameraShape::Rectangle,
            camera_corner_radius_pct: 12,
            camera_aspect: crate::protocol::CameraAspect::Source,
            camera_margin: 32,
            camera_fit: CameraFit::Fill,
            camera_mirror: false,
            camera_zoom: 100,
            camera_offset_x: 0,
            camera_offset_y: 0,
            side_by_side_split: SideBySideSplit::SeventyThirty,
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

    fn config(preset: LayoutPreset, camera: bool, screen: bool) -> SceneConfigParams {
        SceneConfigParams {
            transition_ms: None,
            sources: sources(camera, screen),
            layout: layout(preset),
            video: Some(fallback_video_settings()),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        }
    }

    fn live_camera_status(
        camera_id: &str,
        frame_age_ms: Option<u64>,
        frames_captured: u64,
        sequence: Option<u64>,
    ) -> PreviewCameraStatus {
        PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some(camera_id.to_string()),
            device_unique_id: None,
            target_fps: 30,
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
            frame_age_ms,
            frames_captured,
            dropped_frames: 0,
            sequence,
            updated_at: "t".to_string(),
            message: None,
            no_video: None,
            system_effect: None,
            camera_background: None,
        }
    }

    fn live_screen_status(
        source_id: &str,
        frame_age_ms: Option<u64>,
        frames_captured: u64,
        sequence: Option<u64>,
    ) -> PreviewScreenStatus {
        PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some(source_id.to_string()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: 30,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: Some(true),
            d3d11_texture_available: Some(false),
            source_fps: None,
            frame_age_ms,
            frames_captured,
            dropped_frames: 0,
            sequence,
            include_cursor: true,
            exclude_current_process_windows: true,
            updated_at: "t".to_string(),
            message: None,
            matched_protected_window_ids: None,
        }
    }

    #[test]
    fn required_sources_follow_the_built_scene() {
        let both = scene_from_capture_config(config(LayoutPreset::ScreenCamera, true, true));
        assert_eq!(
            required_scene_sources(&both),
            SceneSourceNeeds {
                camera: true,
                screen: true
            }
        );

        let camera_only = scene_from_capture_config(config(LayoutPreset::CameraOnly, true, true));
        assert_eq!(
            required_scene_sources(&camera_only),
            SceneSourceNeeds {
                camera: true,
                screen: false
            }
        );

        let screen_only = scene_from_capture_config(config(LayoutPreset::ScreenOnly, true, true));
        assert_eq!(
            required_scene_sources(&screen_only),
            SceneSourceNeeds {
                camera: false,
                screen: true
            }
        );
    }

    #[test]
    fn swap_is_hot_only_when_every_needed_source_is_live() {
        let needs = SceneSourceNeeds {
            camera: true,
            screen: true,
        };
        assert_eq!(
            plan_live_swap(
                MutationKind::LayoutSetPreset,
                needs,
                SourceLiveness {
                    camera: true,
                    screen: true
                }
            ),
            ApplyMode::Hot
        );
        assert_eq!(
            plan_live_swap(
                MutationKind::LayoutSetPreset,
                needs,
                SourceLiveness {
                    camera: false,
                    screen: true
                }
            ),
            ApplyMode::Warm
        );
        assert_eq!(
            missing_sources(
                needs,
                SourceLiveness {
                    camera: false,
                    screen: false
                }
            ),
            vec!["screen", "camera"]
        );
    }

    #[test]
    fn source_device_switch_is_always_warm() {
        let needs = SceneSourceNeeds {
            camera: true,
            screen: true,
        };
        assert_eq!(
            plan_live_swap(
                MutationKind::SourceDeviceSwitch,
                needs,
                SourceLiveness {
                    camera: true,
                    screen: true
                }
            ),
            ApplyMode::Warm
        );
    }

    #[test]
    fn unneeded_sources_never_block_a_hot_swap() {
        // screen-only while the camera is dark: camera liveness is irrelevant.
        let needs = SceneSourceNeeds {
            camera: false,
            screen: true,
        };
        assert_eq!(
            plan_live_swap(
                MutationKind::LayoutSetPreset,
                needs,
                SourceLiveness {
                    camera: false,
                    screen: true
                }
            ),
            ApplyMode::Hot
        );
    }

    #[test]
    fn live_revisions_always_beat_session_start_revisions() {
        // Session start stamps wallclock millis; a live commit must never be rejected
        // by the compositor's stale-revision guard.
        let session_revision = 1_781_038_338_044_u64;
        let next = next_scene_revision(Some(session_revision), session_revision - 10_000);
        assert_eq!(next, session_revision + 1);

        // And when the compositor is behind wallclock, jump to wallclock.
        assert_eq!(next_scene_revision(Some(5), 1_000), 1_000);
        assert_eq!(next_scene_revision(None, 1_000), 1_000);
    }

    #[test]
    fn renderer_local_revisions_are_below_backend_assigned_commits() {
        let current_compositor_revision = 1_781_038_338_044_u64;
        let renderer_local_revision = 7;

        assert!(
            renderer_local_revision < current_compositor_revision,
            "this is the stale renderer-counter shape this module must defeat"
        );
        assert_eq!(
            next_scene_revision(Some(current_compositor_revision), renderer_local_revision),
            current_compositor_revision + 1
        );
    }

    #[tokio::test]
    async fn idle_reload_behind_a_session_is_superseded_with_its_own_code_and_leaves_the_scene() {
        let state = test_state();
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub("check"));
        let scene_before = state.scene.lock().await.clone();
        let params = config(LayoutPreset::CameraOnly, true, false);
        let scene = scene_from_capture_config(params.clone());

        let error =
            commit_idle_scene_with_layout(&state, &scene, params.layout, None, &params.sources)
                .await
                .expect_err("an idle reload never commits over a session");

        assert_eq!(
            error.downcast_ref::<IdleSceneReloadSuperseded>(),
            Some(&IdleSceneReloadSuperseded)
        );
        assert_eq!(
            idle_scene_reload_failure_code(&error, "scene-commit-failed"),
            SCENE_RELOAD_SUPERSEDED_CODE
        );
        assert_eq!(*state.scene.lock().await, scene_before);
        assert_eq!(
            idle_scene_reload_failure_code(&anyhow::anyhow!("other"), "scene-commit-failed"),
            "scene-commit-failed"
        );
    }

    #[tokio::test]
    async fn concurrent_scene_commits_are_strictly_ordered_and_keep_one_truth() {
        let state = test_state();
        let mut first_scene =
            scene_from_capture_config(config(LayoutPreset::CameraOnly, true, false));
        first_scene.id = "scene:concurrent:first".to_string();
        first_scene.name = "Concurrent First".to_string();
        let first_layout = layout(LayoutPreset::CameraOnly);
        let mut second_scene =
            scene_from_capture_config(config(LayoutPreset::ScreenOnly, false, true));
        second_scene.id = "scene:concurrent:second".to_string();
        second_scene.name = "Concurrent Second".to_string();
        let second_layout = layout(LayoutPreset::ScreenOnly);
        let barrier = Arc::new(Barrier::new(3));

        let first_state = state.clone();
        let first_barrier = Arc::clone(&barrier);
        let first = tokio::spawn(async move {
            first_barrier.wait().await;
            commit_scene_with_layout_at_time(&first_state, &first_scene, first_layout, None, 1_000)
                .await
                .expect("first concurrent scene commit")
        });
        let second_state = state.clone();
        let second_barrier = Arc::clone(&barrier);
        let second = tokio::spawn(async move {
            second_barrier.wait().await;
            commit_scene_with_layout_at_time(
                &second_state,
                &second_scene,
                second_layout,
                None,
                1_000,
            )
            .await
            .expect("second concurrent scene commit")
        });

        barrier.wait().await;
        let first = first.await.expect("first commit task");
        let second = second.await.expect("second commit task");
        let (earlier, later) = if first.scene_revision < second.scene_revision {
            (&first, &second)
        } else {
            (&second, &first)
        };

        assert!(
            earlier.scene_revision < later.scene_revision,
            "concurrent commits reused scene revision {}",
            earlier.scene_revision
        );
        assert_eq!(*state.scene.lock().await, later.scene);
        let compositor = state.compositor.lock().await.status.clone();
        assert_eq!(compositor.scene_revision, Some(later.scene_revision));
        assert_eq!(
            compositor.scene_id.as_deref(),
            Some(later.scene.id.as_str())
        );
        assert_eq!(
            compositor.scene_layout,
            later.compositor_status.scene_layout
        );
    }

    #[test]
    fn a_preset_missing_its_source_names_the_source_in_its_code() {
        // A Windows tester set Screen to None on Side by side; every later
        // scene and background change then answered `layout-preview-failed`,
        // which the toast can only turn into "try again".
        let screen =
            super::preset_selection_blocker(&config(LayoutPreset::SideBySide, true, false))
                .expect("Side by side needs a screen");
        assert_eq!(screen.kind, "screen");
        assert_eq!(screen.code(), LAYOUT_SCREEN_NOT_SELECTED_CODE);
        let error = anyhow::Error::from(screen);
        assert_eq!(
            layout_failure_code(&error, "layout-preview-failed"),
            LAYOUT_SCREEN_NOT_SELECTED_CODE
        );
        assert_eq!(
            layout_failure_code(&error, "layout-live-failed"),
            LAYOUT_SCREEN_NOT_SELECTED_CODE
        );
        assert!(error.to_string().contains("needs a screen or window"));

        let mut unfeedable = config(LayoutPreset::ScreenOnly, false, false);
        unfeedable.sources.screen_id = Some("screen:avfoundation:7".to_string());
        assert_eq!(
            super::preset_selection_blocker(&unfeedable).map(|b| b.code()),
            Some(LAYOUT_SCREEN_NOT_SELECTED_CODE)
        );

        let camera =
            super::preset_selection_blocker(&config(LayoutPreset::CameraOnly, false, true))
                .expect("Camera only needs a camera");
        assert_eq!(camera.code(), LAYOUT_CAMERA_NOT_SELECTED_CODE);
        assert_eq!(
            layout_failure_code(&anyhow::Error::from(camera), "layout-preview-failed"),
            LAYOUT_CAMERA_NOT_SELECTED_CODE
        );
    }

    #[tokio::test]
    async fn the_preview_route_refuses_a_missing_screen_with_its_own_code() {
        let state = test_state();
        let error = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: config(LayoutPreset::SideBySide, true, false),
            },
        )
        .await
        .expect_err("Side by side without a screen must not commit");
        assert_eq!(
            layout_failure_code(&error, "layout-preview-failed"),
            LAYOUT_SCREEN_NOT_SELECTED_CODE
        );
    }

    #[test]
    fn preset_selection_blockers_are_exact() {
        let preset_selection_blocker =
            |params: &SceneConfigParams| super::preset_selection_blocker(params).map(|b| b.message);
        let blocked = preset_selection_blocker(&config(LayoutPreset::CameraOnly, false, true));
        assert!(blocked.is_some_and(|message| message.contains("needs a camera")));

        let blocked = preset_selection_blocker(&config(LayoutPreset::ScreenCamera, true, false));
        assert!(blocked.is_some_and(|message| message.contains("needs a screen")));

        assert_eq!(
            preset_selection_blocker(&config(LayoutPreset::SideBySide, true, true)),
            None
        );
        let mut test_pattern = config(LayoutPreset::ScreenOnly, false, false);
        test_pattern.sources.test_pattern = true;
        assert_eq!(preset_selection_blocker(&test_pattern), None);

        let mut legacy_screen = config(LayoutPreset::SideBySide, true, false);
        legacy_screen.sources.screen_id = Some("screen:avfoundation:7".to_string());
        assert!(
            preset_selection_blocker(&legacy_screen)
                .is_some_and(|message| message.contains("native screen"))
        );

        let windows_screen = config(LayoutPreset::ScreenOnly, false, false);
        assert_eq!(
            preset_selection_blocker(&windows_screen),
            Some(
                "Layout preset ScreenOnly needs a screen or window, but none is selected. Pick one, then switch."
                    .to_string()
            )
        );

        let mut windows_dxgi = config(LayoutPreset::ScreenOnly, false, false);
        windows_dxgi.sources.screen_id = Some("screen:dxgi:00000000000003f1:2".to_string());
        assert_eq!(preset_selection_blocker(&windows_dxgi), None);

        let mut windows_gdigrab = config(LayoutPreset::ScreenOnly, false, false);
        windows_gdigrab.sources.screen_id = Some("screen:gdigrab:desktop".to_string());
        assert_eq!(preset_selection_blocker(&windows_gdigrab), None);

        let mut macos_screencapturekit = config(LayoutPreset::ScreenOnly, false, false);
        macos_screencapturekit.sources.screen_id = Some("screen:screencapturekit:1".to_string());
        assert_eq!(preset_selection_blocker(&macos_screencapturekit), None);

        // Linux portal sources feed the CPU/BMP proof compositor, not a
        // native CAMetalLayer / DXGI surface.
        let mut linux_portal_monitor = config(LayoutPreset::ScreenOnly, false, false);
        linux_portal_monitor.sources.screen_id =
            Some(crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID.to_string());
        assert_eq!(preset_selection_blocker(&linux_portal_monitor), None);

        let mut linux_portal_window = config(LayoutPreset::ScreenOnly, false, false);
        linux_portal_window.sources.window_id =
            Some(crate::linux_portal_capture::PORTAL_WINDOW_SOURCE_ID.to_string());
        assert_eq!(preset_selection_blocker(&linux_portal_window), None);

        let mut linux_portal_screen_camera = config(LayoutPreset::ScreenCamera, true, false);
        linux_portal_screen_camera.sources.screen_id =
            Some(crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID.to_string());
        assert_eq!(preset_selection_blocker(&linux_portal_screen_camera), None);

        let mut bogus_portal = config(LayoutPreset::ScreenOnly, false, false);
        bogus_portal.sources.screen_id = Some("screen:portal:0".to_string());
        assert!(
            preset_selection_blocker(&bogus_portal)
                .is_some_and(|message| message.contains("cannot feed the native compositor"))
        );

        assert!(screen_source_is_native(Some("screen:screencapturekit:1")));
        assert!(screen_source_is_native(Some(
            "screen:dxgi:00000000000003f1:2"
        )));
        assert!(screen_source_is_native(Some("screen:gdigrab:desktop")));
        assert!(!screen_source_is_native(Some(
            crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID
        )));
        assert!(!window_source_is_native(Some(
            crate::linux_portal_capture::PORTAL_WINDOW_SOURCE_ID
        )));
        assert!(screen_source_can_feed_compositor(Some(
            crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID
        )));
        assert!(window_source_can_feed_compositor(Some(
            crate::linux_portal_capture::PORTAL_WINDOW_SOURCE_ID
        )));
        assert!(!screen_source_can_feed_compositor(Some(
            "screen:avfoundation:7"
        )));
        assert!(!screen_source_can_feed_compositor(Some("screen:portal:0")));
    }

    #[tokio::test]
    async fn portal_screen_only_preview_starts_cpu_compositor_with_live_pixels() {
        let state = test_state();
        let portal_id = crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID;
        let video = fallback_video_settings();
        crate::preview_screen::test_install_live_screen_generation(
            &state, portal_id, 3, 11, &video,
        )
        .await;
        crate::preview_screen::test_publish_screen_pixels(
            &state,
            12,
            [0x20, 0x40, 0x80, 0xff],
            std::time::Instant::now(),
        )
        .await;

        let mut params = config(LayoutPreset::ScreenOnly, false, true);
        params.sources.screen_id = Some(portal_id.to_string());
        let scene = scene_from_capture_config(params.clone());
        let committed = tokio::time::timeout(
            Duration::from_secs(5),
            commit_scene_with_layout(&state, &scene, params.layout, None),
        )
        .await
        .expect("idle portal ScreenOnly commit must not block on portal start")
        .expect("portal ScreenOnly preview scene must commit");

        assert!(committed.applied);
        assert_eq!(committed.mode, "idle");
        assert!(!screen_source_is_native(Some(portal_id)));
        assert!(screen_source_can_feed_compositor(Some(portal_id)));
        assert!(crate::linux_portal_capture::parse_portal_source_id(portal_id).is_some());
        assert!(crate::screen_capture::parse_screencapturekit_display_id(portal_id).is_none());

        let compositor = committed.compositor_status;
        assert_eq!(
            compositor.state,
            crate::protocol::CompositorState::Live,
            "idle portal ScreenOnly must start the CPU preview compositor, not leave it stopped"
        );
        assert!(compositor.run_id.is_some());
        assert!(
            compositor.scene_sources.iter().any(|source| {
                source.visible
                    && source.kind == crate::protocol::CompositorSceneSourceKind::Screen
                    && source.device_id.as_deref() == Some(portal_id)
            }),
            "compositor scene must keep the portal screen layer: {:?}",
            compositor.scene_sources
        );

        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            crate::compositor::stop_compositor(&state),
        )
        .await;
    }

    #[test]
    fn camera_freshness_and_screen_presence_are_source_specific() {
        let mut camera = PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: None,
            device_unique_id: None,
            target_fps: 30,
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
            frame_age_ms: Some(120),
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            updated_at: "t".to_string(),
            message: None,
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        assert!(camera_status_is_live(&camera));
        camera.frame_age_ms = Some(SOURCE_FRESH_FRAME_MAX_AGE_MS + 1);
        assert!(!camera_status_is_live(&camera));
        camera.frame_age_ms = None;
        assert!(!camera_status_is_live(&camera));
        camera.frame_age_ms = Some(120);
        camera.state = PreviewCameraState::Starting;
        assert!(!camera_status_is_live(&camera));

        let mut screen = PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some("screen:a".to_string()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: 30,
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
            frame_age_ms: Some(120),
            frames_captured: 10,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: true,
            updated_at: "t".to_string(),
            message: None,
            matched_protected_window_ids: None,
        };
        assert!(screen_status_is_live(&screen));
        screen.frame_age_ms = Some(SOURCE_FRESH_FRAME_MAX_AGE_MS + 1);
        assert!(screen_status_is_live(&screen));
        screen.frame_age_ms = None;
        screen.frames_captured = 0;
        assert!(!screen_status_is_live(&screen));
    }

    #[test]
    fn target_camera_liveness_requires_requested_device() {
        let camera = PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some("camera:a".to_string()),
            device_unique_id: None,
            target_fps: 30,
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
            frame_age_ms: Some(120),
            frames_captured: 10,
            dropped_frames: 0,
            sequence: None,
            updated_at: "t".to_string(),
            message: None,
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        let mut target = sources(true, true);
        target.camera_id = Some("camera:b".to_string());
        assert!(!target_camera_status_is_live(&camera, Some(&target)));
        target.camera_id = Some("camera:a".to_string());
        assert!(target_camera_status_is_live(&camera, Some(&target)));
    }

    #[tokio::test]
    async fn transaction_liveness_rejects_old_devices_when_new_ids_are_requested() {
        let state = test_state();
        state.cameras.lock_main().await.status =
            live_camera_status("camera:old", Some(0), 1, Some(1));
        state.preview_screen.lock().await.status =
            live_screen_status("screen:screencapturekit:old", Some(0), 1, Some(1));
        let target = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:screencapturekit:new".to_string()),
            window_id: None,
            camera_id: Some("camera:new".to_string()),
            microphone_id: None,
            test_pattern: false,
        };

        let live = source_liveness(&state, &target).await;

        assert_eq!(live, SourceLiveness::default());
    }

    #[tokio::test]
    async fn screen_retirement_waiting_for_transition_does_not_hold_layout_intents() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(1),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("first intent");
        let held_transition =
            crate::preview_screen::acquire_preview_screen_transition(&state).await;
        let retirement_state = state.clone();
        let retirement = tokio::spawn(async move {
            retire_unused_sources_after_commit(
                &retirement_state,
                intent_id,
                SceneSourceNeeds {
                    camera: true,
                    screen: false,
                },
            )
            .await;
        });
        tokio::task::yield_now().await;

        let winner = tokio::time::timeout(
            Duration::from_millis(100),
            begin_layout_intent(
                &state,
                Some(2),
                SceneSourceNeeds {
                    camera: false,
                    screen: true,
                },
            ),
        )
        .await
        .expect("native transition wait must not block a newer layout intent")
        .expect("newer intent");
        assert_eq!(winner, 2);

        drop(held_transition);
        retirement.await.expect("retirement task");
    }

    #[tokio::test]
    async fn camera_start_cancellation_waiting_for_transition_does_not_hold_layout_intents() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(10),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("camera intent");
        let camera_identity = crate::preview_camera::test_install_starting_camera_generation(
            &state,
            "camera:avfoundation:test",
            &default_layout_settings(),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let held_transition =
            crate::preview_camera::acquire_preview_camera_transition(&state).await;
        let cancel_state = state.clone();
        let cancellation = tokio::spawn(async move {
            cancel_pending_source_start_for_intent(
                &cancel_state,
                intent_id,
                "camera",
                Some(&camera_identity),
                None,
            )
            .await;
        });
        tokio::task::yield_now().await;

        let winner = tokio::time::timeout(
            Duration::from_millis(100),
            begin_layout_intent(
                &state,
                Some(11),
                SceneSourceNeeds {
                    camera: false,
                    screen: true,
                },
            ),
        )
        .await
        .expect("camera transition wait must not block a newer layout intent")
        .expect("newer intent");
        assert_eq!(winner, 11);

        drop(held_transition);
        cancellation.await.expect("cancellation task");
    }

    #[tokio::test]
    async fn screen_retirement_serializes_new_intent_and_preserves_winner() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(1),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("first layout intent should register");

        // Hold the registry so retirement can acquire transition -> intent ->
        // preview runtime, but cannot commit the atomic consumer-release/detach
        // edge. A newer intent must remain blocked until that edge finishes.
        let registry = state.source_registry.lock().await;
        let retirement_state = state.clone();
        let retirement = tokio::spawn(async move {
            retire_unused_sources_after_commit(
                &retirement_state,
                intent_id,
                SceneSourceNeeds {
                    camera: true,
                    screen: false,
                },
            )
            .await;
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if state.layout_intents.try_lock().is_err() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retirement must hold the intent guard at the detach edge");

        let winner_state = state.clone();
        let winner = tokio::spawn(async move {
            let intent_id = begin_layout_intent(
                &winner_state,
                Some(2),
                SceneSourceNeeds {
                    camera: false,
                    screen: true,
                },
            )
            .await
            .expect("newer screen intent should register after retirement detaches");
            let target = sources(false, true);
            winner_state.preview_screen.lock().await.status = live_screen_status(
                target.screen_id.as_deref().expect("selected screen"),
                Some(0),
                1,
                Some(1),
            );
            (intent_id, target)
        });
        tokio::task::yield_now().await;
        assert!(
            !winner.is_finished(),
            "newer screen intent registered before old retirement detached"
        );

        drop(registry);
        retirement.await.expect("screen retirement task");
        let (winner_id, winner_target) = winner.await.expect("newer screen intent task");

        let intents = state.layout_intents.lock().await;
        assert_eq!(intents.latest_intent_id, winner_id);
        assert!(intents.latest_needs_screen);
        drop(intents);
        assert!(source_liveness(&state, &winner_target).await.screen);
    }

    /// A superseded waiter whose joined start returns first sees the newer
    /// intent's retirement (a stopped screen reads `SourceMissing`). It must
    /// report the supersession, never a capture failure of its own; the
    /// current intent keeps its real failure.
    #[tokio::test]
    async fn a_source_start_failure_after_supersession_reports_the_supersession() {
        let state = test_state();
        let screen_only = SceneSourceNeeds {
            camera: false,
            screen: true,
        };
        let older = begin_layout_intent(&state, Some(10), screen_only)
            .await
            .expect("older intent should register");
        let newer = begin_layout_intent(&state, Some(11), SceneSourceNeeds::default())
            .await
            .expect("newer intent should register");
        let failure = "Screen capture failed to start for the live preview layout switch \
             (SourceMissing): Stopping native screen preview; teardown remains exclusively owned.";

        let superseded = source_start_failure(&state, older, failure.to_string()).await;
        assert!(
            superseded
                .to_string()
                .contains("superseded by newer intent 11"),
            "{superseded}"
        );

        let current = source_start_failure(&state, newer, failure.to_string()).await;
        assert_eq!(current.to_string(), failure);
    }

    #[tokio::test]
    async fn superseded_layout_stops_waiting_for_an_in_flight_native_source_start() {
        let state = test_state();
        let stale_intent = begin_layout_intent(
            &state,
            Some(10),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("stale screen intent should register");
        let source_waiter_started = Arc::new(Barrier::new(2));
        let source_waiter_dropped = Arc::new(AtomicBool::new(false));
        let source_task = {
            let source_waiter_started = Arc::clone(&source_waiter_started);
            let source_waiter_dropped = Arc::clone(&source_waiter_dropped);
            tokio::spawn(async move {
                let _drop_flag = DropFlag(source_waiter_dropped);
                source_waiter_started.wait().await;
                std::future::pending::<u64>().await
            })
        };
        let waiter_state = state.clone();
        let waiter = tokio::spawn(async move {
            await_layout_source_start(
                &waiter_state,
                stale_intent,
                Duration::from_secs(5),
                false,
                "screen",
                None,
                SourceStartAdmission::default(),
                None,
                source_task,
            )
            .await
        });
        source_waiter_started.wait().await;

        begin_layout_intent(
            &state,
            Some(11),
            SceneSourceNeeds {
                camera: true,
                screen: true,
            },
        )
        .await
        .expect("newer camera intent should register");
        let result = tokio::time::timeout(Duration::from_millis(500), waiter)
            .await
            .expect("superseded layout waiter must return promptly")
            .expect("layout waiter task");

        assert!(
            result
                .expect_err("stale layout must not accept the source")
                .to_string()
                .contains("superseded")
        );
        // `source_task` is only the command-facing waiter. The physical
        // transition was already queued under a process-owned supervisor, so
        // supersession must cancel this wrapper promptly; queued supervisor
        // continuation and owner transfer have dedicated preview source tests.
        tokio::time::timeout(Duration::from_millis(500), async {
            while !source_waiter_dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("supersession must cancel the disposable source-start waiter");
    }

    #[tokio::test]
    async fn superseded_unneeded_source_start_is_aborted_before_late_registration() {
        let state = test_state();
        let stale_intent = begin_layout_intent(
            &state,
            Some(15),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("stale screen intent should register");
        let start_dropped = Arc::new(AtomicBool::new(false));
        let source_task = {
            let flag = DropFlag(Arc::clone(&start_dropped));
            tokio::spawn(async move {
                let _flag = flag;
                std::future::pending::<u64>().await
            })
        };
        let waiter_state = state.clone();
        let waiter = tokio::spawn(async move {
            await_layout_source_start(
                &waiter_state,
                stale_intent,
                Duration::from_secs(5),
                false,
                "screen",
                None,
                SourceStartAdmission::default(),
                None,
                source_task,
            )
            .await
        });
        tokio::task::yield_now().await;

        begin_layout_intent(
            &state,
            Some(16),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("newer camera-only intent should register");
        let result = tokio::time::timeout(Duration::from_millis(500), waiter)
            .await
            .expect("superseded layout waiter must return promptly")
            .expect("layout waiter task");

        assert!(
            result
                .expect_err("stale layout must not accept the source")
                .to_string()
                .contains("superseded")
        );
        assert!(
            start_dropped.load(Ordering::Acquire),
            "a source the winner does not need must be canceled before it can register after retirement"
        );
    }

    #[tokio::test]
    async fn layout_source_start_timeout_invalidates_the_pending_current_start() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(20),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("screen intent should register");
        let pending = crate::preview_screen::test_install_starting_screen_generation(
            &state,
            "screen:screencapturekit:pending",
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let source_task = tokio::spawn(async { std::future::pending::<u64>().await });

        let result = tokio::time::timeout(
            Duration::from_millis(500),
            await_layout_source_start(
                &state,
                intent_id,
                Duration::from_millis(50),
                false,
                "screen",
                None,
                SourceStartAdmission {
                    camera: None,
                    screen: Some(pending),
                },
                None,
                source_task,
            ),
        )
        .await
        .expect("the transaction deadline must bound native startup")
        .expect_err("pending native startup must time out");

        assert!(result.to_string().contains("timed out"));
        assert_ne!(
            preview_screen_status(&state).await.state,
            PreviewScreenState::Starting,
            "timeout must invalidate the pending lease so it cannot install later"
        );
    }

    #[tokio::test]
    async fn late_camera_live_between_expiry_sample_and_cancel_is_preserved() {
        let state = test_state();
        let target = sources(true, false);
        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(201), needs)
            .await
            .expect("camera intent");
        let expired = crate::preview_camera::test_install_starting_camera_generation(
            &state,
            target.camera_id.as_deref().expect("target camera"),
            &default_layout_settings(),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let sampled = source_readiness(&state, &target).await;
        assert!(!sampled.live.camera, "expiry sample must see Starting");

        crate::preview_camera::test_publish_starting_camera_live(
            &state,
            &expired,
            target.camera_id.as_deref().expect("target camera"),
            &default_layout_settings(),
            &fallback_video_settings(),
        )
        .await;
        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            Some(&expired),
            None,
            &target,
        )
        .await;

        assert!(refreshed.live.camera);
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Live,
            "stale timeout cancellation must not stop a camera which already published Live"
        );
    }

    #[tokio::test]
    async fn expired_camera_generation_cannot_cancel_a_newer_starting_generation() {
        let state = test_state();
        let target = sources(true, false);
        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(203), needs)
            .await
            .expect("camera intent");
        let expired = crate::preview_camera::test_install_starting_camera_generation(
            &state,
            target.camera_id.as_deref().expect("target camera"),
            &default_layout_settings(),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let winner = crate::preview_camera::test_install_starting_camera_generation(
            &state,
            "camera:avfoundation:newer-public-command",
            &default_layout_settings(),
            &fallback_video_settings(),
            None,
        )
        .await;
        // The independently admitted winner is already current when the old
        // layout reaches its expiry sample. Cleanup must still carry G1 from
        // layout admission rather than discovering and cancelling G2 here.
        let sampled = source_readiness(&state, &target).await;
        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            Some(&expired),
            None,
            &target,
        )
        .await;

        assert!(!refreshed.live.camera);
        let (status, identity) = preview_camera_status_and_starting_identity(&state).await;
        assert_eq!(status.state, PreviewCameraState::Starting);
        assert_eq!(
            identity.as_ref(),
            Some(&winner),
            "G1 timeout cleanup must not invalidate the independently admitted G2"
        );
    }

    #[tokio::test]
    async fn exact_expired_camera_generation_is_invalidated() {
        let state = test_state();
        let target = sources(true, false);
        let needs = SceneSourceNeeds {
            camera: true,
            screen: false,
        };
        let intent_id = begin_layout_intent(&state, Some(204), needs)
            .await
            .expect("camera intent");
        let expired = crate::preview_camera::test_install_starting_camera_generation(
            &state,
            target.camera_id.as_deref().expect("target camera"),
            &default_layout_settings(),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let sampled = source_readiness(&state, &target).await;

        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            Some(&expired),
            None,
            &target,
        )
        .await;

        assert!(!refreshed.live.camera);
        let (status, identity) = preview_camera_status_and_starting_identity(&state).await;
        assert_ne!(status.state, PreviewCameraState::Starting);
        assert!(identity.is_none());
    }

    #[tokio::test]
    async fn late_screen_live_between_expiry_sample_and_cancel_is_preserved() {
        let state = test_state();
        let target = sources(false, true);
        let needs = SceneSourceNeeds {
            camera: false,
            screen: true,
        };
        let intent_id = begin_layout_intent(&state, Some(202), needs)
            .await
            .expect("screen intent");
        let expired = crate::preview_screen::test_install_starting_screen_generation(
            &state,
            selected_screen_source_id(&target).expect("target screen"),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let sampled = source_readiness(&state, &target).await;
        assert!(!sampled.live.screen, "expiry sample must see Starting");

        crate::preview_screen::test_install_live_screen_generation(
            &state,
            selected_screen_source_id(&target).expect("target screen"),
            expired.generation,
            1,
            &fallback_video_settings(),
        )
        .await;
        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            None,
            Some(&expired),
            &target,
        )
        .await;

        assert!(refreshed.live.screen);
        assert_eq!(
            preview_screen_status(&state).await.state,
            PreviewScreenState::Live,
            "stale timeout cancellation must not stop a screen which already published Live"
        );
    }

    #[tokio::test]
    async fn expired_screen_generation_cannot_cancel_a_newer_starting_generation() {
        let state = test_state();
        let target = sources(false, true);
        let needs = SceneSourceNeeds {
            camera: false,
            screen: true,
        };
        let intent_id = begin_layout_intent(&state, Some(205), needs)
            .await
            .expect("screen intent");
        let expired = crate::preview_screen::test_install_starting_screen_generation(
            &state,
            selected_screen_source_id(&target).expect("target screen"),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let winner = crate::preview_screen::test_install_starting_screen_generation(
            &state,
            "screen:screencapturekit:newer-public-command",
            &fallback_video_settings(),
            None,
        )
        .await;
        let sampled = source_readiness(&state, &target).await;

        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            None,
            Some(&expired),
            &target,
        )
        .await;

        assert!(!refreshed.live.screen);
        let (status, identity) =
            crate::preview_screen::preview_screen_status_and_starting_identity(&state).await;
        assert_eq!(status.state, PreviewScreenState::Starting);
        assert_eq!(identity.as_ref(), Some(&winner));
    }

    #[tokio::test]
    async fn exact_expired_screen_generation_is_invalidated() {
        let state = test_state();
        let target = sources(false, true);
        let needs = SceneSourceNeeds {
            camera: false,
            screen: true,
        };
        let intent_id = begin_layout_intent(&state, Some(206), needs)
            .await
            .expect("screen intent");
        let expired = crate::preview_screen::test_install_starting_screen_generation(
            &state,
            selected_screen_source_id(&target).expect("target screen"),
            &fallback_video_settings(),
            Some(intent_id),
        )
        .await;
        let sampled = source_readiness(&state, &target).await;

        let refreshed = cancel_expired_source_starts_and_refresh_readiness(
            &state,
            intent_id,
            needs,
            &sampled,
            None,
            Some(&expired),
            &target,
        )
        .await;

        assert!(!refreshed.live.screen);
        let (status, identity) =
            crate::preview_screen::preview_screen_status_and_starting_identity(&state).await;
        assert_ne!(status.state, PreviewScreenState::Starting);
        assert!(identity.is_none());
    }

    #[test]
    fn live_source_start_budgets_are_source_specific() {
        assert_eq!(warm_source_start_timeout("camera"), Duration::from_secs(15));
        assert_eq!(warm_source_start_timeout("screen"), Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn camera_transition_supervisor_owns_timeout_while_blocked_behind_recovery_gate() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(21),
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
        )
        .await
        .expect("camera layout intent");
        let held_transition =
            crate::preview_camera::acquire_preview_camera_transition(&state).await;
        let start_dropped = Arc::new(AtomicBool::new(false));
        let source_state = state.clone();
        let source_task = {
            let start_dropped = Arc::clone(&start_dropped);
            tokio::spawn(async move {
                let _drop_flag = DropFlag(start_dropped);
                let _transition =
                    crate::preview_camera::acquire_preview_camera_transition(&source_state).await;
                42_u64
            })
        };
        let waiter_state = state.clone();
        let waiter = tokio::spawn(async move {
            run_explicit_camera_configuration_transaction(&waiter_state, async {
                await_layout_source_start(
                    &waiter_state,
                    intent_id,
                    WARM_CAMERA_START_TIMEOUT,
                    true,
                    "camera",
                    None,
                    SourceStartAdmission::default(),
                    None,
                    source_task,
                )
                .await
            })
            .await
        });

        sleep(WARM_CAMERA_START_TIMEOUT + Duration::from_secs(1)).await;
        assert!(
            !waiter.is_finished(),
            "layout must not race the camera supervisor with another 15s timeout"
        );
        assert!(
            !start_dropped.load(Ordering::Acquire),
            "the admitted operator generation must remain owned while recovery releases the gate"
        );
        let in_flight_mutation_epoch = state.capture_recovery_camera_mutation_epoch();
        assert!(
            state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active(),
            "the layout mutation must reject health admission while camera start is gate-blocked"
        );

        drop(held_transition);
        let (value, first_frame_deadline) = waiter
            .await
            .expect("layout waiter task")
            .expect("camera supervisor completion remains authoritative");
        assert_eq!(value, 42);
        assert_eq!(
            first_frame_deadline.saturating_duration_since(Instant::now()),
            WARM_CAMERA_START_TIMEOUT,
            "the first-frame budget starts after the transition response"
        );
        assert!(
            !state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active(),
            "layout completion must release its explicit camera mutation lease"
        );
        assert!(
            state.capture_recovery_camera_mutation_epoch() > in_flight_mutation_epoch,
            "layout completion must stale health sampled inside the transaction"
        );
    }

    #[test]
    fn camera_zombie_grace_exceeds_the_camera_warm_start_budget() {
        // If the grace were inside the budget, a switch retry would tear down a
        // session that is still legitimately warming up and restart its clock —
        // a camera slower than the grace could then never come back (the 0.9.51
        // Cam Link retry storm). Retries must join the warm-up, not kill it.
        assert!(
            crate::preview_camera::CAMERA_FIRST_FRAME_REUSE_GRACE
                > warm_source_start_timeout("camera"),
            "CAMERA_FIRST_FRAME_REUSE_GRACE must stay above WARM_CAMERA_START_TIMEOUT"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn screen_source_start_budget_accepts_an_eight_second_start() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(21),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("screen intent should register");
        let source_task = tokio::spawn(async {
            sleep(Duration::from_secs(8)).await;
            42_u64
        });

        let result = await_layout_source_start(
            &state,
            intent_id,
            warm_source_start_timeout("screen"),
            false,
            "screen",
            None,
            SourceStartAdmission::default(),
            None,
            source_task,
        )
        .await;

        assert_eq!(
            result
                .expect("an eight-second screen start should fit its budget")
                .0,
            42
        );
    }

    #[tokio::test(start_paused = true)]
    async fn screen_source_start_budget_begins_after_old_stream_teardown() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(22),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("screen intent should register");
        let (restart_ready_tx, restart_ready_rx) = oneshot::channel();
        let source_task = tokio::spawn(async move {
            sleep(Duration::from_secs(8)).await;
            let _ = restart_ready_tx.send(());
            sleep(Duration::from_secs(8)).await;
            42_u64
        });

        let result = await_layout_source_start(
            &state,
            intent_id,
            warm_source_start_timeout("screen"),
            false,
            "screen",
            Some(restart_ready_rx),
            SourceStartAdmission::default(),
            None,
            source_task,
        )
        .await;

        assert_eq!(
            result
                .expect("teardown time must not consume the screen startup budget")
                .0,
            42
        );
    }

    #[tokio::test]
    async fn screen_source_start_timeout_surfaces_the_native_start_error() {
        let state = test_state();
        let intent_id = begin_layout_intent(
            &state,
            Some(23),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("screen intent should register");
        {
            let mut screen = state.preview_screen.lock().await;
            screen.status.state = PreviewScreenState::Failed;
            screen.status.message = Some(
                "ScreenCaptureKit stream failed to start: display was disconnected".to_string(),
            );
        }
        let source_task = tokio::spawn(async { std::future::pending::<u64>().await });

        let error = await_layout_source_start(
            &state,
            intent_id,
            Duration::from_millis(1),
            false,
            "screen",
            None,
            SourceStartAdmission::default(),
            None,
            source_task,
        )
        .await
        .expect_err("pending native startup must time out");

        assert!(
            error
                .to_string()
                .contains("ScreenCaptureKit stream failed to start: display was disconnected")
        );
    }

    #[tokio::test]
    async fn screen_readiness_timeout_surfaces_the_native_start_error() {
        let state = test_state();
        let target = sources(false, true);
        let intent_id = begin_layout_intent(
            &state,
            Some(24),
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
        )
        .await
        .expect("screen intent should register");
        {
            let mut screen = state.preview_screen.lock().await;
            screen.status = live_screen_status(
                target.screen_id.as_deref().expect("selected screen"),
                None,
                0,
                None,
            );
            screen.status.state = PreviewScreenState::Failed;
            screen.status.message = Some(
                "ScreenCaptureKit stream failed to start: display was disconnected".to_string(),
            );
        }

        let error = wait_for_sources_ready(
            &state,
            intent_id,
            SourceReadinessDeadlines {
                camera: None,
                screen: Some(Instant::now()),
                camera_admission: None,
                screen_admission: None,
            },
            SceneSourceNeeds {
                camera: false,
                screen: true,
            },
            &target,
            "source device switch",
        )
        .await
        .expect_err("a failed screen start must block the switch");

        assert!(
            error
                .to_string()
                .contains("ScreenCaptureKit stream failed to start: display was disconnected")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn screen_readiness_budget_is_not_extended_by_a_later_camera_deadline() {
        let state = test_state();
        let target = sources(true, true);
        let needs = SceneSourceNeeds {
            camera: true,
            screen: true,
        };
        let intent_id = begin_layout_intent(&state, Some(25), needs)
            .await
            .expect("dual-source intent should register");
        let started = Instant::now();
        let camera_start = tokio::spawn(async {
            sleep(Duration::from_secs(20)).await;
            42_u64
        });

        let error = await_layout_source_start(
            &state,
            intent_id,
            Duration::from_secs(20),
            true,
            "camera",
            None,
            SourceStartAdmission::default(),
            Some(SourceReadinessGuard {
                source_label: "screen",
                deadline: started + WARM_SCREEN_START_TIMEOUT,
                target_sources: target,
                admission: SourceStartAdmission::default(),
            }),
            camera_start,
        )
        .await
        .expect_err("the screen must fail at its own deadline");

        assert_eq!(Instant::now() - started, WARM_SCREEN_START_TIMEOUT);
        assert!(error.to_string().contains("screen (15s)"));
        assert!(!error.to_string().contains("camera (15s)"));
    }

    #[test]
    fn target_camera_liveness_accepts_fresh_frame_store_evidence() {
        let camera = PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some("camera:a".to_string()),
            device_unique_id: None,
            target_fps: 30,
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
            frames_captured: 10,
            dropped_frames: 0,
            sequence: None,
            updated_at: "t".to_string(),
            message: None,
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        let mut target = sources(true, true);
        target.camera_id = Some("camera:a".to_string());
        let frame = PreviewCameraFrameInfo {
            sequence: 10,
            width: 1280,
            height: 720,
            frame_age_ms: 120,
        };

        assert!(target_camera_is_live(&camera, Some(frame), Some(&target)));
        assert!(!target_camera_status_is_live(&camera, Some(&target)));
    }

    #[test]
    fn target_screen_liveness_requires_requested_source() {
        let screen = PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some("screen:a".to_string()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: 30,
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
            frame_age_ms: Some(120),
            frames_captured: 10,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: true,
            updated_at: "t".to_string(),
            message: None,
            matched_protected_window_ids: None,
        };
        let mut target = sources(false, true);
        target.screen_id = Some("screen:b".to_string());
        assert!(!target_screen_status_is_live(&screen, Some(&target)));
        target.screen_id = Some("screen:a".to_string());
        assert!(target_screen_status_is_live(&screen, Some(&target)));
    }

    #[test]
    fn target_screen_liveness_accepts_fresh_frame_store_evidence() {
        let screen = PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some("screen:a".to_string()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: 30,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: Some(true),
            d3d11_texture_available: Some(false),
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: true,
            updated_at: "t".to_string(),
            message: None,
            matched_protected_window_ids: None,
        };
        let mut target = sources(false, true);
        target.screen_id = Some("screen:a".to_string());
        let frame = PreviewScreenFrameInfo {
            sequence: 10,
            width: 3840,
            height: 2160,
            frame_age_ms: SOURCE_FRESH_FRAME_MAX_AGE_MS + 1,
        };

        assert!(target_screen_is_live(&screen, Some(frame), Some(&target)));
        assert!(!target_screen_status_is_live(&screen, Some(&target)));
    }

    #[test]
    fn target_screen_liveness_accepts_static_screen_frame_presence() {
        let screen = live_screen_status(
            "screen:a",
            Some(SOURCE_FRESH_FRAME_MAX_AGE_MS + 1),
            24,
            Some(24),
        );
        let mut target = sources(false, true);
        target.screen_id = Some("screen:a".to_string());

        assert!(target_screen_status_is_live(&screen, Some(&target)));
    }

    #[test]
    fn target_screen_liveness_rejects_source_without_initial_frame() {
        let screen = live_screen_status("screen:a", None, 0, None);
        let mut target = sources(false, true);
        target.screen_id = Some("screen:a".to_string());

        assert!(!target_screen_status_is_live(&screen, Some(&target)));
    }

    #[test]
    fn missing_readiness_messages_name_camera_freshness_and_screen_initial_frame() {
        let camera = live_camera_status(
            "camera:a",
            Some(SOURCE_FRESH_FRAME_MAX_AGE_MS + 1),
            42,
            Some(42),
        );
        let screen = live_screen_status("screen:a", None, 0, None);
        let mut target = sources(true, true);
        target.camera_id = Some("camera:a".to_string());
        target.screen_id = Some("screen:a".to_string());
        let readiness = SourceReadiness {
            live: SourceLiveness {
                camera: false,
                screen: false,
            },
            camera_status: camera,
            screen_status: screen,
            camera_frame: None,
            screen_frame: None,
        };

        let messages = missing_readiness_messages(
            SceneSourceNeeds {
                camera: true,
                screen: true,
            },
            &readiness,
            Some(&target),
        );

        assert_eq!(messages.len(), 2);
        // 42 frames were captured and went stale — this is the stale wording,
        // not the never-delivered wording.
        assert!(messages[0].contains("camera frames stopped or went stale"));
        assert!(messages[0].contains("latest frame age: 1501ms"));
        assert!(messages[1].contains("screen/window produced no initial frame"));
        assert!(messages[1].contains("frames captured: 0"));
    }

    #[test]
    fn missing_readiness_messages_distinguish_a_camera_that_never_delivered() {
        // The Cam Link zombie shape: Live status, zero frames ever, no frame
        // store entry. The message must say "never delivered", not "stale",
        // and must carry the dropped counter so a silent-device failure can be
        // told apart from an unusable-format failure in field reports.
        let mut camera = live_camera_status("camera:a", None, 0, None);
        camera.dropped_frames = 7;
        let mut target = sources(true, false);
        target.camera_id = Some("camera:a".to_string());
        let readiness = SourceReadiness {
            live: SourceLiveness {
                camera: false,
                screen: false,
            },
            camera_status: camera,
            screen_status: live_screen_status("screen:unused", None, 0, None),
            camera_frame: None,
            screen_frame: None,
        };

        let messages = missing_readiness_messages(
            SceneSourceNeeds {
                camera: true,
                screen: false,
            },
            &readiness,
            Some(&target),
        );

        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("camera session never delivered a frame"));
        assert!(messages[0].contains("frames captured: 0"));
        assert!(messages[0].contains("dropped: 7"));
        assert!(messages[0].contains("latest frame age: none"));
    }

    /// The camera id whose start seam never opens a device: a warm start on
    /// it reports the slot as it stands. With a frameless slot installed, the
    /// base shows the real readiness wait and its bail, never a TCC prompt.
    const FRAMELESS_TEST_CAMERA: &str = "camera:iso-runtime";

    fn freeform_arrangement_of(params: &SceneConfigParams, scene: &Scene) -> SceneConfigParams {
        use crate::protocol::{ArrangementMode, SourceTransformOverride};
        let mut freeform = params.clone();
        freeform.layout.arrangement_mode = ArrangementMode::Freeform;
        freeform.layout.source_transform_overrides = scene
            .sources
            .iter()
            .map(|source| {
                let override_box = match source.kind {
                    SceneSourceKind::Camera => SourceTransformOverride {
                        x: 0.7,
                        y: 0.7,
                        width: 0.25,
                        height: 0.25,
                        crop_left: 0.0,
                        crop_top: 0.0,
                        crop_right: 0.0,
                        crop_bottom: 0.0,
                    },
                    // The streamer's box: 9.3% in, 90.7% wide and tall.
                    _ => SourceTransformOverride {
                        x: 0.093,
                        y: 0.093,
                        width: 0.907,
                        height: 0.907,
                        crop_left: 0.0,
                        crop_top: 0.0,
                        crop_right: 0.0,
                        crop_bottom: 0.0,
                    },
                };
                (source.id.clone(), override_box)
            })
            .collect();
        freeform
    }

    /// Plan 216 A1 (red first): the streamer's Freeform click. Their MacBook
    /// camera acked Live and never sent a frame, the scene already composed
    /// it, and the click only rearranged the same two sources. A change that
    /// adds no source never waits for one (D1).
    #[tokio::test(start_paused = true)]
    async fn an_arrangement_only_change_never_waits_for_a_frameless_camera_the_scene_composes() {
        let state = test_state();
        let mut params = config(LayoutPreset::ScreenCamera, true, true);
        params.sources.camera_id = Some(FRAMELESS_TEST_CAMERA.to_string());
        let video = params.video.clone().unwrap();
        crate::preview_camera::test_install_live_camera_for_layout(
            &state,
            FRAMELESS_TEST_CAMERA,
            &params.layout,
            &video,
        )
        .await;
        crate::preview_screen::test_install_live_screen_generation(
            &state,
            params.sources.screen_id.as_deref().unwrap(),
            1,
            1,
            &video,
        )
        .await;
        let installed = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: params.clone(),
            },
        )
        .await
        .expect("the scene installs while both sources are live");
        assert_eq!(installed.mode, "idle");

        // The camera then stops for good: Live, zero frames, past the reuse
        // grace (the plan's support bundle).
        crate::preview_camera::test_install_frameless_live_camera_for_layout(
            &state,
            FRAMELESS_TEST_CAMERA,
            &params.layout,
            &video,
        )
        .await;
        assert!(
            !camera_status_is_live(&preview_camera_status(&state).await),
            "the scenario needs a camera that is not delivering frames"
        );

        let applied = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(2),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: freeform_arrangement_of(&params, &installed.scene),
            },
        )
        .await
        .expect("an arrangement-only change commits without waiting for the camera");
        assert_eq!(
            applied.mode, "idle",
            "the same sources rearranged must never go through a warm start"
        );
        assert_eq!(
            applied
                .compositor_status
                .scene_layout
                .as_ref()
                .map(|layout| layout.arrangement_mode),
            Some(crate::protocol::ArrangementMode::Freeform)
        );
        let camera = preview_camera_status(&state).await;
        assert_eq!(camera.state, PreviewCameraState::Live);
        assert_eq!(
            camera.frames_captured, 0,
            "the scene change leaves the frameless camera to the recovery driver"
        );
    }

    /// Plan 216 A1: a switch that ADDS a camera still waits for its first
    /// frame, and gives up after the budget when it never comes. A2 letting
    /// this commit is a STOP condition.
    #[tokio::test(start_paused = true)]
    async fn a_switch_that_adds_a_camera_still_waits_for_its_first_frame() {
        let state = test_state();
        let screen_only = config(LayoutPreset::ScreenOnly, false, true);
        let video = screen_only.video.clone().unwrap();
        crate::preview_screen::test_install_live_screen_generation(
            &state,
            screen_only.sources.screen_id.as_deref().unwrap(),
            1,
            1,
            &video,
        )
        .await;
        let installed = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: screen_only.clone(),
            },
        )
        .await
        .expect("the screen-only scene installs");
        assert!(
            installed
                .scene
                .sources
                .iter()
                .all(|source| source.kind != SceneSourceKind::Camera),
            "the installed scene must compose no camera"
        );

        // The camera comes up Live but frameless before the switch.
        let mut with_camera = config(LayoutPreset::ScreenCamera, true, true);
        with_camera.sources.camera_id = Some(FRAMELESS_TEST_CAMERA.to_string());
        crate::preview_camera::test_install_frameless_live_camera_for_layout(
            &state,
            FRAMELESS_TEST_CAMERA,
            &with_camera.layout,
            &video,
        )
        .await;

        let error = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(2),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: with_camera,
            },
        )
        .await
        .expect_err("a switch that adds a frameless camera must not commit");
        let message = error.to_string();
        assert!(
            message.contains("exceeded its source-start/readiness budget"),
            "the switch must wait out the camera budget, got: {message}"
        );
        assert!(
            message.contains("camera"),
            "the refusal must name the camera, got: {message}"
        );
        let compositor = state.compositor.lock().await.status.clone();
        assert_eq!(
            compositor
                .scene_layout
                .as_ref()
                .map(|layout| layout.layout_preset.clone()),
            Some(LayoutPreset::ScreenOnly),
            "the previous scene stays the program"
        );
    }

    /// Plan 216 A2: what the program already composes never counts toward
    /// readiness; what a change adds, or changes the device of, still does.
    #[test]
    fn readiness_covers_only_the_sources_a_change_adds() {
        let both = scene_from_capture_config(config(LayoutPreset::ScreenCamera, true, true));
        let needs = required_scene_sources(&both);
        assert_eq!(
            needs,
            SceneSourceNeeds {
                camera: true,
                screen: true
            }
        );

        // The same two sources rearranged: nothing to wait for.
        let same = readiness_needs(needs, already_composed_sources(Some(&both), &both));
        assert_eq!(same, SceneSourceNeeds::default());

        // No program scene yet (first install): everything waits.
        assert_eq!(
            readiness_needs(needs, already_composed_sources(None, &both)),
            needs
        );

        // Screen only on program, Screen + camera asked for: the camera waits.
        let screen_only = scene_from_capture_config(config(LayoutPreset::ScreenOnly, false, true));
        assert_eq!(
            readiness_needs(needs, already_composed_sources(Some(&screen_only), &both)),
            SceneSourceNeeds {
                camera: true,
                screen: false
            }
        );

        // Another camera device: a device change is an add.
        let mut other_camera = config(LayoutPreset::ScreenCamera, true, true);
        other_camera.sources.camera_id = Some("camera:avfoundation-native:7".to_string());
        let other_camera = scene_from_capture_config(other_camera);
        assert_eq!(
            readiness_needs(needs, already_composed_sources(Some(&both), &other_camera)),
            SceneSourceNeeds {
                camera: true,
                screen: false
            }
        );

        // A camera the program composes hidden is not on program: showing it
        // waits for its frame.
        let mut hidden = config(LayoutPreset::ScreenCamera, true, true);
        hidden.layout.source_visibility.camera = false;
        let hidden = scene_from_capture_config(hidden);
        assert_eq!(
            readiness_needs(needs, already_composed_sources(Some(&hidden), &both)),
            SceneSourceNeeds {
                camera: true,
                screen: false
            }
        );
    }

    /// Plan 216 A2: a composed source is skipped only while its capture runs.
    /// A frameless Live camera (the streamer's) is skipped; a failed or
    /// stopped one is started and waited for, since nothing else starts it.
    #[test]
    fn readiness_skips_a_composed_source_only_while_it_captures() {
        let composed = SceneSourceNeeds {
            camera: true,
            screen: true,
        };
        let frameless = live_camera_status("camera:a", None, 0, None);
        let screen = live_screen_status("screen:screencapturekit:1", Some(10), 30, Some(30));
        assert_eq!(
            composed_and_running(composed, &frameless, &screen),
            composed
        );

        let mut starting = frameless.clone();
        starting.state = PreviewCameraState::Starting;
        assert!(composed_and_running(composed, &starting, &screen).camera);

        for stopped in [
            PreviewCameraState::Disconnected,
            PreviewCameraState::Failed,
            PreviewCameraState::DeviceMissing,
            PreviewCameraState::PermissionNeeded,
        ] {
            let mut camera = frameless.clone();
            camera.state = stopped.clone();
            assert!(
                !composed_and_running(composed, &camera, &screen).camera,
                "{stopped:?} must be started and waited for"
            );
        }

        let mut failed_screen = screen.clone();
        failed_screen.state = PreviewScreenState::Failed;
        assert_eq!(
            composed_and_running(composed, &frameless, &failed_screen),
            SceneSourceNeeds {
                camera: true,
                screen: false
            }
        );
        // Nothing composed: nothing skipped, whatever runs.
        assert_eq!(
            composed_and_running(SceneSourceNeeds::default(), &frameless, &screen),
            SceneSourceNeeds::default()
        );
    }

    /// Plan 216 A3 (D5): when a switch gives up on a source, the refusal
    /// names the source's kind in its code, on the idle and the live route.
    #[tokio::test(start_paused = true)]
    async fn a_source_that_never_arrives_names_its_kind_in_the_error_code() {
        let state = test_state();
        let screen_only = config(LayoutPreset::ScreenOnly, false, true);
        let video = screen_only.video.clone().unwrap();
        crate::preview_screen::test_install_live_screen_generation(
            &state,
            screen_only.sources.screen_id.as_deref().unwrap(),
            1,
            1,
            &video,
        )
        .await;
        apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(1),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: screen_only,
            },
        )
        .await
        .expect("the screen-only scene installs");
        let mut with_camera = config(LayoutPreset::ScreenCamera, true, true);
        with_camera.sources.camera_id = Some(FRAMELESS_TEST_CAMERA.to_string());
        crate::preview_camera::test_install_frameless_live_camera_for_layout(
            &state,
            FRAMELESS_TEST_CAMERA,
            &with_camera.layout,
            &video,
        )
        .await;

        let preview_error = apply_layout_preview(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(2),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: with_camera.clone(),
            },
        )
        .await
        .expect_err("adding a frameless camera must not commit");
        let not_ready = preview_error
            .downcast_ref::<LayoutSourceNotReady>()
            .expect("the readiness refusal is typed");
        assert_eq!(not_ready.kind, "camera");
        assert_eq!(
            layout_failure_code(&preview_error, "layout-preview-failed"),
            LAYOUT_CAMERA_NOT_READY_CODE
        );
        assert!(
            preview_error
                .to_string()
                .contains("exceeded its source-start/readiness budget"),
            "the message keeps the diagnostic detail: {preview_error}"
        );

        // The live route (a session running) answers the same way.
        *state.recording.lock().await =
            Some(crate::recording::test_active_recording_stub("not-ready"));
        state
            .live_source_switch
            .lock()
            .unwrap()
            .start("not-ready".into(), with_camera.sources.clone());
        let live_error = apply_layout_live(
            &state,
            SceneLayoutApplyParams {
                intent_id: Some(3),
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: with_camera,
            },
        )
        .await
        .expect_err("the live switch must not commit either");
        assert_eq!(
            layout_failure_code(&live_error, "layout-live-failed"),
            LAYOUT_CAMERA_NOT_READY_CODE
        );

        // Any other failure keeps the route's own code.
        assert_eq!(
            layout_failure_code(&anyhow::anyhow!("superseded"), "layout-live-failed"),
            "layout-live-failed"
        );
        assert_eq!(
            LayoutSourceNotReady {
                kind: "screen",
                message: String::new()
            }
            .code(),
            LAYOUT_SCREEN_NOT_READY_CODE
        );
    }
}

#[cfg(target_os = "macos")]
use std::time::Duration;

use crate::protocol::Device;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::protocol::DeviceKind;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::protocol::DeviceStatus;
use crate::protocol::{AppWindowUnavailableReason, ResolveAppWindowParams, ResolveAppWindowResult};

const SCREEN_CAPTUREKIT_PREFIX: &str = "screen:screencapturekit:";
const WINDOW_CAPTUREKIT_PREFIX: &str = "window:screencapturekit:";
const WINDOWS_DXGI_SCREEN_PREFIX: &str = "screen:dxgi:";
const WINDOWS_GDIGRAB_DESKTOP_ID: &str = "screen:gdigrab:desktop";
#[cfg(target_os = "macos")]
const SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(12);

/// Whether native capture callbacks provide a continuous cadence signal that
/// can corroborate complete-frame and compositor-fresh rate decay.
///
/// ScreenCaptureKit reports idle/status callbacks even when a desktop is
/// static. Windows desktop duplication and gdigrab are damage-driven here, so
/// their callback/publication counters cannot prove a capture-rate collapse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenCaptureCallbackCadence {
    Authoritative,
    DamageDriven,
}

impl ScreenCaptureCallbackCadence {
    pub(crate) fn is_authoritative(self) -> bool {
        self == Self::Authoritative
    }
}

/// Plan 219 S1: where a picked ScreenCaptureKit window is right now, from
/// one window-server lookup (no ScreenCaptureKit discovery round trip).
///
/// ScreenCaptureKit's on-screen list (the one capture starts from) drops a
/// window the moment it is minimized, its app is hidden, or it sits on
/// another desktop; the window server still lists it, without the on-screen
/// mark. A window that is not listed at all was closed or its app quit.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowPresence {
    /// Listed and on screen: a capture of it delivers frames.
    OnScreen { name: String },
    /// Listed but not on screen (minimized, hidden app, another desktop):
    /// a running stream goes silent and resumes by itself on restore; a new
    /// stream starts but never delivers a complete frame.
    OffScreen { name: String },
    /// Not listed by the window server: closed, or its app quit.
    Gone,
}

#[cfg(any(target_os = "macos", test))]
impl WindowPresence {
    /// What the streamer sees when a start (Record, Go Live, a scene) finds
    /// the picked window only out of sight.
    /// The name is the window's app and title, the way Sources lists it.
    pub(crate) fn out_of_sight_start_message(name: &str) -> String {
        format!("{name} is minimized, hidden or on another desktop. Bring it back, then try again.")
    }

    /// What the streamer sees when the picked window was closed.
    pub(crate) fn closed_message() -> String {
        "The window you picked was closed. Pick it again in Sources.".to_string()
    }

    /// The health notice while a captured window is out of sight (plan 219
    /// S1): the picture holds its last frame and comes back on its own.
    pub(crate) fn out_of_sight_paused_message(name: &str) -> String {
        format!(
            "{name} is minimized, hidden or on another desktop. The picture is paused until it's back."
        )
    }

    /// The health notice when the window is back and frames flow again.
    pub(crate) fn back_message(name: &str) -> String {
        format!("{name} is back. The picture is moving again.")
    }
}

/// The name Sources shows for a window: "App - Title", or whichever half the
/// window server knows, or "The window" when it knows neither.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn window_presence_name(owner: Option<&str>, title: Option<&str>) -> String {
    let owner = owner.map(str::trim).filter(|value| !value.is_empty());
    let title = title.map(str::trim).filter(|value| !value.is_empty());
    match (owner, title) {
        (Some(owner), Some(title)) => format!("{owner} - {title}"),
        (Some(owner), None) => owner.to_string(),
        (None, Some(title)) => title.to_string(),
        (None, None) => "The window".to_string(),
    }
}

/// Plan 219 S1: presence of one ScreenCaptureKit window id. macOS only; the
/// other platforms have no equivalent trap (their window lists are not
/// filtered by visibility) and keep their behaviour.
#[cfg(target_os = "macos")]
pub(crate) fn window_presence(window_id: u32) -> WindowPresence {
    macos::window_presence(window_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsDxgiSourceId {
    pub adapter_luid: u64,
    pub output_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCaptureSources {
    pub devices: Vec<Device>,
    pub warnings: Vec<String>,
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppPreviewsParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPreview {
    bundle_id: String,
    name: String,
    pid: i32,
    window_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    front_window_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    front_window_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
}

pub fn app_previews(params: AppPreviewsParams) -> Result<Vec<AppPreview>, String> {
    #[cfg(target_os = "macos")]
    {
        macos::app_previews(params)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = params;
        Ok(Vec::new())
    }
}

// `sources.scene_pictures`' wire types are the protocol's (plan 260, L2);
// the TS mirror reads the same fixture.
// Params/Result are used on every OS; the picture types are used on macOS
// (and in tests). Keep the public re-export for callers.
#[cfg_attr(not(any(test, target_os = "macos")), allow(unused_imports))]
pub use crate::protocol::scene_pictures::{
    ScenePictureOutcome, ScenePictureTarget, ScenePicturesParams, ScenePicturesResult,
};

/// The privacy recheck after the blocking task returns to the async RPC
/// dispatcher too: a hide or show during the batch refuses every picture.
pub trait GuardScenePictures {
    fn guard_privacy(
        self,
        start: crate::screen_privacy::ScreenPrivacyView,
        current: crate::screen_privacy::ScreenPrivacyView,
    ) -> Self;
}

impl GuardScenePictures for ScenePicturesResult {
    fn guard_privacy(
        self,
        start: crate::screen_privacy::ScreenPrivacyView,
        current: crate::screen_privacy::ScreenPrivacyView,
    ) -> Self {
        if scene_pictures_admitted(start, current) {
            self
        } else {
            let mut refused = Self::unavailable(
                self.pictures
                    .into_iter()
                    .map(|picture| picture.target)
                    .collect(),
                "hidden",
            );
            refused.elapsed_ms = self.elapsed_ms;
            refused
        }
    }
}

/// A hide/show during discovery or screenshot completion invalidates the batch,
/// even if the screen is visible again by the time the pictures are ready.
fn scene_pictures_admitted(
    start: crate::screen_privacy::ScreenPrivacyView,
    current: crate::screen_privacy::ScreenPrivacyView,
) -> bool {
    !start.hidden && !current.hidden && start.span == current.span
}

pub fn scene_pictures(
    params: ScenePicturesParams,
    privacy: std::sync::Arc<crate::screen_privacy::ScreenPrivacyGate>,
) -> Result<ScenePicturesResult, String> {
    let started = std::time::Instant::now();
    let start = privacy.view();
    let mut result = if !scene_pictures_admitted(start, privacy.view()) {
        ScenePicturesResult::unavailable(params.targets, "hidden")
    } else {
        #[cfg(target_os = "macos")]
        {
            macos::scene_pictures(&params, &privacy, start)?
        }
        #[cfg(not(target_os = "macos"))]
        {
            ScenePicturesResult::unavailable(params.targets, "unsupported")
        }
    };
    result = result.guard_privacy(start, privacy.view());
    result.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    tracing::debug!(
        elapsed_ms = result.elapsed_ms,
        targets = result.pictures.len(),
        "scene pictures"
    );
    Ok(result)
}

#[cfg(any(target_os = "macos", test))]
fn preview_size(width: u32, height: u32, max_width: Option<u32>) -> (u32, u32) {
    let max_width = max_width.unwrap_or(320).clamp(160, 640);
    let target_width = width.max(1).min(max_width);
    (
        target_width,
        ((height as f64 * target_width as f64 / width.max(1) as f64).round() as u32).max(1),
    )
}

#[cfg(any(target_os = "macos", test))]
fn scene_picture_window_admitted(presence: &WindowPresence, frame_capturable: bool) -> bool {
    matches!(presence, WindowPresence::OnScreen { .. }) && frame_capturable
}

#[cfg(any(target_os = "macos", test))]
fn scene_picture_size(width: u32, height: u32, max_width: Option<u32>) -> (u32, u32) {
    let target_width = width.max(1).min(max_width.unwrap_or(240).clamp(32, 640));
    (
        target_width,
        ((height as f64 * target_width as f64 / width.max(1) as f64).round() as u32).max(1),
    )
}

#[cfg(any(target_os = "macos", test))]
fn preview_data_url(bytes: &[u8]) -> Option<String> {
    use base64::Engine;
    if bytes.len().div_ceil(3) * 4 + 23 > 2_000_000 {
        return None;
    }
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(any(target_os = "macos", test))]
fn build_app_previews(windows: &[AppWindow], host_pid: i32) -> Vec<AppPreview> {
    // Filter before grouping/selection: development Electron apps can share a
    // bundle id with our host, so filtering only the group seed is insufficient.
    let windows: Vec<_> = windows
        .iter()
        .filter(|w| {
            w.pid != host_pid
                && w.pid != std::process::id() as i32
                && w.bundle_id != "dev.theorcdev.videorc"
        })
        .cloned()
        .collect();
    let mut apps = Vec::new();
    for w in &windows {
        if w.bundle_id.is_empty()
            || w.protected
            || is_foreign_session_window_app(Some(&w.app_name))
            || w.layer != 0
            || w.width < 400
            || w.height < 300
            || apps.iter().any(|a: &AppPreview| a.bundle_id == w.bundle_id)
        {
            continue;
        }
        let params = ResolveAppWindowParams {
            bundle_id: w.bundle_id.clone(),
            prefer_window_id: None,
            min_width: None,
            min_height: None,
        };
        let (front_window_id, front_window_title) = match select_app_window(&params, true, &windows)
        {
            ResolveAppWindowResult::Found {
                window_id, title, ..
            } => (Some(window_id), Some(title)),
            _ => (None, None),
        };
        let window_count = windows
            .iter()
            .filter(|other| {
                other.bundle_id == w.bundle_id
                    && !other.protected
                    && other.layer == 0
                    && other.width >= 400
                    && other.height >= 300
            })
            .count();
        apps.push(AppPreview {
            bundle_id: w.bundle_id.clone(),
            name: w.app_name.clone(),
            pid: w.pid,
            window_count,
            front_window_id,
            front_window_title,
            picture: None,
            width: None,
            height: None,
        });
    }
    apps.truncate(512);
    apps
}

/// Plain metadata in front-to-back order; independent of ScreenCaptureKit.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone)]
struct AppWindow {
    pid: i32,
    id: u32,
    bundle_id: String,
    app_name: String,
    title: String,
    width: u32,
    height: u32,
    layer: isize,
    on_screen: bool,
    protected: bool,
}

#[cfg(any(target_os = "macos", test))]
fn select_app_window(
    params: &ResolveAppWindowParams,
    running: bool,
    windows: &[AppWindow],
) -> ResolveAppWindowResult {
    use AppWindowUnavailableReason::*;
    let eligible: Vec<_> = windows
        .iter()
        .filter(|w| {
            w.bundle_id == params.bundle_id
                && !w.protected
                && !is_foreign_session_window_app(Some(&w.app_name))
                && w.layer == 0
                && w.width >= params.min_width.unwrap_or(400)
                && w.height >= params.min_height.unwrap_or(300)
        })
        .collect();
    let preferred = params
        .prefer_window_id
        .as_deref()
        .and_then(parse_screencapturekit_window_id);
    let selected = eligible
        .iter()
        .find(|w| w.on_screen && Some(w.id) == preferred)
        .or_else(|| eligible.iter().find(|w| w.on_screen));
    if let Some(w) = selected {
        ResolveAppWindowResult::Found {
            ok: true,
            window_id: format!("{WINDOW_CAPTUREKIT_PREFIX}{}", w.id),
            title: w.title.clone(),
            width: w.width,
            height: w.height,
        }
    } else {
        ResolveAppWindowResult::Unavailable {
            ok: false,
            reason: if !running {
                NotRunning
            } else if eligible.iter().any(|w| !w.on_screen) {
                Minimized
            } else {
                NoWindow
            },
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn is_protected_notes_window(app: &crate::protocol::DeviceApp, title: &str, host_pid: i32) -> bool {
    title == "Notes"
        && (app.bundle_id == "dev.theorcdev.videorc"
            || app.name == "Videorc"
            || app.pid == host_pid)
}

/// App scenes are macOS-only. Other platforms report not-running.
pub fn resolve_app_window(
    params: &ResolveAppWindowParams,
) -> Result<ResolveAppWindowResult, String> {
    #[cfg(target_os = "macos")]
    {
        macos::resolve_app_window(params)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = params;
        Ok(ResolveAppWindowResult::Unavailable {
            ok: false,
            reason: AppWindowUnavailableReason::NotRunning,
        })
    }
}

pub fn parse_screencapturekit_display_id(id: &str) -> Option<u32> {
    id.strip_prefix(SCREEN_CAPTUREKIT_PREFIX)?.parse().ok()
}

pub fn parse_screencapturekit_window_id(id: &str) -> Option<u32> {
    id.strip_prefix(WINDOW_CAPTUREKIT_PREFIX)?.parse().ok()
}

pub fn parse_windows_dxgi_output_index(id: &str) -> Option<u32> {
    parse_windows_dxgi_source_id(id).map(|source| source.output_index)
}

pub fn parse_windows_dxgi_source_id(id: &str) -> Option<WindowsDxgiSourceId> {
    let value = id.strip_prefix(WINDOWS_DXGI_SCREEN_PREFIX)?;
    let (adapter_luid, output_index) = value.rsplit_once(':')?;
    if adapter_luid.len() != 16 {
        return None;
    }
    Some(WindowsDxgiSourceId {
        adapter_luid: u64::from_str_radix(adapter_luid, 16).ok()?,
        output_index: output_index.parse().ok()?,
    })
}

pub fn is_windows_gdigrab_desktop_screen_id(id: &str) -> bool {
    id == WINDOWS_GDIGRAB_DESKTOP_ID
}

#[cfg(target_os = "macos")]
pub fn list_native_capture_sources() -> NativeCaptureSources {
    macos::list_native_capture_sources()
}

#[cfg(target_os = "windows")]
pub fn list_native_capture_sources() -> NativeCaptureSources {
    windows_native::list_native_capture_sources()
}

/// Native pixel size of a DXGI output. The backend is not DPI aware, so a
/// scaled display's `DesktopCoordinates` read in logical pixels (1280x720 for
/// 1920x1080 at 150%), while Desktop Duplication and WGC hand back
/// native-resolution textures. The D3D11 capture pool sized from the logical
/// size failed its copy contract and the session fell back.
#[cfg(target_os = "windows")]
pub(crate) fn windows_dxgi_output_native_dimensions(
    output_desc: &windows::Win32::Graphics::Dxgi::DXGI_OUTPUT_DESC,
) -> (Option<u32>, Option<u32>) {
    windows_native::dxgi_output_native_dimensions(output_desc)
}

/// The current display mode is never DPI-virtualized, so it wins whenever it
/// is readable; the desktop rectangle is the fallback.
#[cfg(any(test, target_os = "windows"))]
fn windows_output_native_dimensions(
    current_mode: Option<(u32, u32)>,
    desktop: (Option<u32>, Option<u32>),
) -> (Option<u32>, Option<u32>) {
    match current_mode {
        Some((width, height)) if width > 0 && height > 0 => (Some(width), Some(height)),
        _ => desktop,
    }
}

/// Stable material for invalidating Windows GPU capability verdicts when the
/// adapter or its user-mode D3D11 driver changes. On non-Windows platforms the
/// explicit marker keeps shared key construction portable without pretending
/// that a Windows adapter was inspected.
#[cfg(target_os = "windows")]
#[allow(dead_code)] // Reserved for the shared Windows GPU capability-cache key.
pub(crate) fn graphics_adapter_driver_identity() -> String {
    windows_native::graphics_adapter_driver_identity().unwrap_or_else(|reason| {
        // A missing identity must disable cross-call cache reuse. Reusing a
        // verdict under an unknown driver is less safe than probing again.
        format!(
            "windows-adapter-driver-unavailable:{reason}:{}",
            uuid::Uuid::new_v4()
        )
    })
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)] // Portable counterpart for the shared capability-cache key.
pub(crate) fn graphics_adapter_driver_identity() -> String {
    format!(
        "platform={};windows-adapter-driver=not-applicable",
        std::env::consts::OS
    )
}

/// Linux: the desktop portal owns the picker, so the list carries exactly one
/// monitor entry and one window entry whose availability reflects the
/// session environment (Plan 0006).
#[cfg(target_os = "linux")]
#[allow(dead_code)] // Linux production calls `list_native_capture_sources_checked`.
pub fn list_native_capture_sources() -> NativeCaptureSources {
    let environment =
        crate::linux_portal_capture::portal_environment_available(&|key| std::env::var(key).ok());
    linux_capture_sources(environment)
}

/// [`list_native_capture_sources`], and the session bus asked whether a
/// desktop portal with screen sharing is there (`diagnostics.linuxDesktop`'s
/// check, 1.5 s at most): without one the entries are unavailable and say
/// why, instead of failing only once the share starts.
#[cfg(target_os = "linux")]
pub async fn list_native_capture_sources_checked() -> NativeCaptureSources {
    let mut environment =
        crate::linux_portal_capture::portal_environment_available(&|key| std::env::var(key).ok());
    if environment.is_ok()
        && let Some(portal) =
            crate::linux_desktop_check::portal_check_within(std::time::Duration::from_millis(1500))
                .await
    {
        environment = crate::linux_portal_capture::portal_screen_cast_ready(&portal);
    }
    linux_capture_sources(environment)
}

#[cfg(target_os = "linux")]
fn linux_capture_sources(environment: Result<(), String>) -> NativeCaptureSources {
    let warnings = environment
        .as_ref()
        .err()
        .map(|reason| {
            vec![format!(
                "Desktop portal screen capture is unavailable: {reason}."
            )]
        })
        .unwrap_or_default();
    NativeCaptureSources {
        devices: crate::linux_portal_capture::portal_capture_devices(environment),
        warnings,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn list_native_capture_sources() -> NativeCaptureSources {
    NativeCaptureSources {
        devices: Vec::new(),
        warnings: vec!["ScreenCaptureKit is only available on macOS.".to_string()],
    }
}

#[cfg(any(test, target_os = "windows"))]
fn windows_dxgi_screen_device_id(adapter_luid: u64, output_index: u32) -> String {
    format!("{WINDOWS_DXGI_SCREEN_PREFIX}{adapter_luid:016x}:{output_index}")
}

#[cfg(any(test, target_os = "windows"))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct WindowsAdapterDriverIdentity {
    adapter_luid: u64,
    vendor_id: u32,
    device_id: u32,
    subsystem_id: u32,
    revision: u32,
    driver_version: u64,
}

#[cfg(any(test, target_os = "windows"))]
fn windows_adapter_driver_identity_material(
    mut adapters: Vec<WindowsAdapterDriverIdentity>,
) -> Option<String> {
    if adapters.is_empty() {
        return None;
    }
    adapters.sort_unstable();
    Some(
        adapters
            .into_iter()
            .map(|adapter| {
                format!(
                    "luid={:016x};pci={:04x}:{:04x}:{:08x}:{:02x};d3d11-driver={:016x}",
                    adapter.adapter_luid,
                    adapter.vendor_id,
                    adapter.device_id,
                    adapter.subsystem_id,
                    adapter.revision,
                    adapter.driver_version,
                )
            })
            .collect::<Vec<_>>()
            .join("|"),
    )
}

#[cfg(target_os = "windows")]
fn windows_gdigrab_desktop_device() -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        builtin: None,
        only_known_display: None,
        id: WINDOWS_GDIGRAB_DESKTOP_ID.to_string(),
        name: "Desktop".to_string(),
        kind: DeviceKind::Screen,
        status: DeviceStatus::Available,
        detail: Some(
            "Windows gdigrab desktop fallback. Use when DXGI Desktop Duplication is unavailable."
                .to_string(),
        ),
        width: None,
        height: None,
    }
}

#[cfg(any(target_os = "macos", test))]
fn permission_or_unavailable(error: &str) -> DeviceStatus {
    let normalized = error.to_lowercase();
    if normalized.contains("permission")
        || normalized.contains("denied")
        || normalized.contains("not authorized")
        || normalized.contains("tcc")
    {
        DeviceStatus::PermissionRequired
    } else {
        DeviceStatus::Unavailable
    }
}

#[cfg(any(target_os = "macos", test))]
fn should_include_window_metadata(
    is_on_screen: bool,
    layer: isize,
    title: Option<&str>,
    app_name: Option<&str>,
) -> bool {
    // The macOS login window belongs to another GUI session: building an
    // SCContentFilter for it aborts the whole process inside SkyLight
    // (SLSGetDisplaysWithRect assert — F-013). It is also the only "window"
    // ScreenCaptureKit reports while Screen Recording permission is missing,
    // which made it the accidental first-run default. Never offer it.
    if is_foreign_session_window_app(app_name) {
        return false;
    }
    is_on_screen
        && layer >= 0
        && (title.is_some_and(|value| !value.is_empty())
            || app_name.is_some_and(|value| !value.is_empty()))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_foreign_session_window_app(app_name: Option<&str>) -> bool {
    app_name.is_some_and(|value| value.eq_ignore_ascii_case("loginwindow"))
}

/// A display's name in the source picker (plan 213 F1): the name macOS gives
/// it and its pixel size, so two displays can be told apart. `Display N`
/// stands in when macOS gives no name; a display that mirrors another says so.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn display_device_name(
    ordinal: usize,
    system_name: Option<&str>,
    pixel_size: (u32, u32),
    mirrors_another: bool,
) -> String {
    let name = system_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| format!("Display {ordinal}"), str::to_string);
    let (width, height) = pixel_size;
    let size = if width > 0 && height > 0 {
        format!(" · {width} × {height}")
    } else {
        String::new()
    };
    let mirrored = if mirrors_another { " · mirrored" } else { "" };
    format!("{name}{size}{mirrored}")
}

/// What macOS says of one display (plan 213 F3), for the support bundle.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayFacts {
    pub id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its rectangle in points, in the global display space.
    pub frame: DisplayFrame,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Pixels per point.
    pub scale: f64,
    pub main: bool,
    /// The display it mirrors, when it mirrors one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirrors: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct DisplayFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Every display the system has online (plan 213 F3). Blocks for up to the
/// display-name wait, so async callers run it off the runtime.
#[cfg(target_os = "macos")]
pub fn display_facts() -> Vec<DisplayFacts> {
    macos::display_facts()
}

#[cfg(not(target_os = "macos"))]
pub fn display_facts() -> Vec<DisplayFacts> {
    Vec::new()
}

#[cfg(target_os = "windows")]
mod windows_native {
    use super::*;
    use windows::Win32::Foundation::{LUID, RECT};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, DXGI_OUTPUT_DESC,
        IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
    };
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    use windows::core::{Interface, PCWSTR};

    pub fn list_native_capture_sources() -> NativeCaptureSources {
        match list_dxgi_displays() {
            Ok(mut devices) => {
                let mut warnings = Vec::new();
                if devices.is_empty() {
                    warnings.push(
                        "DXGI did not report any attached outputs; offering gdigrab desktop fallback."
                            .to_string(),
                    );
                    devices.push(windows_gdigrab_desktop_device());
                }
                NativeCaptureSources { devices, warnings }
            }
            Err(error) => NativeCaptureSources {
                devices: vec![windows_gdigrab_desktop_device()],
                warnings: vec![format!(
                    "DXGI display discovery failed; offering gdigrab desktop fallback: {error}"
                )],
            },
        }
    }

    /// Confirms that `source` still exists on DXGI adapter 0 — the adapter
    /// FFmpeg's `ddagrab=output_idx=<n>` targets when no device filter is
    /// passed — so a fallback to `ddagrab` never opens a different monitor on
    /// another adapter.
    pub(crate) fn verify_dxgi_output_for_ddagrab(
        source: WindowsDxgiSourceId,
    ) -> Result<u32, WindowsDdagrabResolveError> {
        let adapters =
            list_dxgi_adapter_outputs().map_err(|_| WindowsDdagrabResolveError::DisplayNotFound)?;
        resolve_windows_dxgi_ddagrab_output(&adapters, source)
    }

    fn list_dxgi_adapter_outputs() -> windows::core::Result<Vec<DxgiAdapterOutputs>> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut adapters = Vec::new();
        let mut adapter_index = 0;
        loop {
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            let adapter_desc = unsafe { adapter.GetDesc1()? };
            let mut output_count = 0;
            loop {
                match unsafe { adapter.EnumOutputs(output_count) } {
                    Ok(_) => output_count += 1,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(error) => return Err(error),
                }
            }
            adapters.push(DxgiAdapterOutputs {
                adapter_luid: adapter_luid_u64(adapter_desc.AdapterLuid),
                output_count,
            });
            adapter_index += 1;
        }
        Ok(adapters)
    }

    pub fn graphics_adapter_driver_identity() -> Result<String, String> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(windows_error_code)?;
        let mut identities = Vec::new();
        let mut adapter_index = 0;
        loop {
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(windows_error_code(error)),
            };
            adapter_index += 1;

            let description = unsafe { adapter.GetDesc1() }.map_err(windows_error_code)?;
            if description.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            // ID3D11Device is unsupported here (DXGI_ERROR_UNSUPPORTED); see
            // recording::query_windows_graphics_adapter_driver_identity.
            let driver_version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
                .map_err(windows_error_code)?;
            identities.push(WindowsAdapterDriverIdentity {
                adapter_luid: adapter_luid_u64(description.AdapterLuid),
                vendor_id: description.VendorId,
                device_id: description.DeviceId,
                subsystem_id: description.SubSysId,
                revision: description.Revision,
                driver_version: driver_version as u64,
            });
        }
        windows_adapter_driver_identity_material(identities)
            .ok_or_else(|| "no-hardware-dxgi-adapter".to_string())
    }

    fn windows_error_code(error: windows::core::Error) -> String {
        format!("hresult-{:08x}", error.code().0 as u32)
    }

    fn list_dxgi_displays() -> windows::core::Result<Vec<Device>> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut devices = Vec::new();
        let mut adapter_index = 0;

        loop {
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };

            append_adapter_outputs(&mut devices, &adapter)?;
            adapter_index += 1;
        }

        Ok(devices)
    }

    fn append_adapter_outputs(
        devices: &mut Vec<Device>,
        adapter: &IDXGIAdapter1,
    ) -> windows::core::Result<()> {
        let adapter_desc = unsafe { adapter.GetDesc1()? };
        let adapter_luid = adapter_luid_u64(adapter_desc.AdapterLuid);
        let adapter_name = utf16_z(&adapter_desc.Description);
        let mut output_index = 0;

        loop {
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            let output_desc = unsafe { output.GetDesc()? };
            let output_name = utf16_z(&output_desc.DeviceName)
                .unwrap_or_else(|| format!("DXGI output {output_index}"));
            let (width, height) = dxgi_output_native_dimensions(&output_desc);
            devices.push(Device {
                app: None,
                window_title: None,
                display_uuid: None,
                builtin: None,
                only_known_display: None,
                id: windows_dxgi_screen_device_id(adapter_luid, output_index),
                name: format!("Display {}", devices.len() + 1),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: Some(windows_dxgi_display_detail(
                    adapter_name.as_deref(),
                    &output_name,
                )),
                width,
                height,
            });
            output_index += 1;
        }

        Ok(())
    }

    pub(super) fn dxgi_output_native_dimensions(
        output_desc: &DXGI_OUTPUT_DESC,
    ) -> (Option<u32>, Option<u32>) {
        let mut mode = DEVMODEW {
            dmSize: u16::try_from(std::mem::size_of::<DEVMODEW>()).unwrap_or(u16::MAX),
            ..Default::default()
        };
        // SAFETY: DeviceName is DXGI's NUL-terminated GDI device name and the
        // DEVMODEW is initialized local storage with dmSize set.
        let current_mode = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(output_desc.DeviceName.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
        }
        .as_bool()
        .then_some((mode.dmPelsWidth, mode.dmPelsHeight));
        super::windows_output_native_dimensions(
            current_mode,
            rect_dimensions(output_desc.DesktopCoordinates),
        )
    }

    fn adapter_luid_u64(luid: LUID) -> u64 {
        (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart)
    }

    fn rect_dimensions(rect: RECT) -> (Option<u32>, Option<u32>) {
        (
            positive_span(rect.left, rect.right),
            positive_span(rect.top, rect.bottom),
        )
    }

    fn positive_span(start: i32, end: i32) -> Option<u32> {
        end.checked_sub(start)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DxgiAdapterOutputs {
    pub adapter_luid: u64,
    pub output_count: u32,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsDdagrabResolveError {
    /// The chosen DXGI adapter or output index is no longer attached.
    DisplayNotFound,
    /// The chosen display belongs to a secondary DXGI adapter; FFmpeg's
    /// `ddagrab=output_idx=<n>` opens adapter 0 and would capture another screen.
    NonDefaultAdapter,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn resolve_windows_dxgi_ddagrab_output(
    adapters: &[DxgiAdapterOutputs],
    source: WindowsDxgiSourceId,
) -> Result<u32, WindowsDdagrabResolveError> {
    let Some((adapter_index, adapter)) = adapters
        .iter()
        .enumerate()
        .find(|(_, adapter)| adapter.adapter_luid == source.adapter_luid)
    else {
        return Err(WindowsDdagrabResolveError::DisplayNotFound);
    };
    if source.output_index >= adapter.output_count {
        return Err(WindowsDdagrabResolveError::DisplayNotFound);
    }
    if adapter_index != 0 {
        return Err(WindowsDdagrabResolveError::NonDefaultAdapter);
    }
    Ok(source.output_index)
}

#[cfg(target_os = "windows")]
pub(crate) fn verify_windows_dxgi_output_for_ddagrab(
    source: WindowsDxgiSourceId,
) -> Result<u32, WindowsDdagrabResolveError> {
    windows_native::verify_dxgi_output_for_ddagrab(source)
}

#[cfg(any(test, target_os = "windows"))]
fn windows_dxgi_display_detail(adapter_name: Option<&str>, output_name: &str) -> String {
    match adapter_name {
        Some(adapter_name) if !adapter_name.is_empty() => {
            format!("Windows DXGI output {output_name} on {adapter_name}.")
        }
        _ => format!("Windows DXGI output {output_name}."),
    }
}

#[cfg(any(test, target_os = "windows"))]
fn utf16_z(value: &[u16]) -> Option<String> {
    let len = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    let text = String::from_utf16_lossy(&value[..len]);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use super::*;
    use block2::RcBlock;
    // Scoped here (not at the top of the file) so the Windows arm never sees
    // an unused import — PR #59 deleted the top-level `use std::sync::mpsc`
    // as apparently-unused and broke the macOS build.
    use dispatch2::DispatchQueue;
    use objc2::MainThreadMarker;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSScreen;
    use objc2_core_foundation::{CFRetained, CFUUID};
    use objc2_core_graphics::{
        CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMirrorsDisplay,
        CGDisplayMode, CGError, CGGetActiveDisplayList, CGGetOnlineDisplayList, CGMainDisplayID,
        CGPreflightScreenCaptureAccess,
    };
    use objc2_foundation::{NSError, NSNumber, NSString, ns_string};
    use objc2_screen_capture_kit::{SCShareableContent, SCWindow};
    use std::collections::HashMap;
    use std::ptr::NonNull;
    use std::sync::mpsc;

    use objc2::rc::Retained;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    /// How long a listing waits for AppKit's display names (plan 213 F1).
    const DISPLAY_NAMES_TIMEOUT: Duration = Duration::from_millis(500);

    #[link(name = "ColorSync", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayCreateUUIDFromDisplayID(display: CGDirectDisplayID) -> Option<NonNull<CFUUID>>;
    }

    /// The display's UUID (plan 213 F1): its identity across a reconnect,
    /// which may hand it a new display id.
    pub(crate) fn display_uuid(display_id: CGDirectDisplayID) -> Option<String> {
        // SAFETY: the caller owns the returned CFUUID; null for no display.
        let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(display_id) }?;
        let uuid = unsafe { CFRetained::from_raw(uuid) };
        let bytes = uuid.uuid_bytes();
        let uuid = uuid::Uuid::from_bytes([
            bytes.byte0,
            bytes.byte1,
            bytes.byte2,
            bytes.byte3,
            bytes.byte4,
            bytes.byte5,
            bytes.byte6,
            bytes.byte7,
            bytes.byte8,
            bytes.byte9,
            bytes.byte10,
            bytes.byte11,
            bytes.byte12,
            bytes.byte13,
            bytes.byte14,
            bytes.byte15,
        ]);
        Some(format!("{:X}", uuid.hyphenated()))
    }

    /// The name macOS gives each display (`NSScreen.localizedName`), by
    /// display id (plan 213 F1). AppKit answers on the main thread, whose run
    /// loop the backend keeps turning (main.rs); where nothing turns it the
    /// wait times out and the names fall back to `Display N`.
    pub(crate) fn display_names() -> HashMap<CGDirectDisplayID, String> {
        if let Some(mtm) = MainThreadMarker::new() {
            return screen_names(mtm);
        }
        let (tx, rx) = mpsc::channel();
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                let _ = tx.send(screen_names(mtm));
            }
        });
        rx.recv_timeout(DISPLAY_NAMES_TIMEOUT).unwrap_or_default()
    }

    /// Fresh WindowServer IDs, shared by discovery and the F-021 guard.
    pub(crate) fn online_display_ids() -> Vec<CGDirectDisplayID> {
        let mut ids: [CGDirectDisplayID; 32] = [0; 32];
        let mut count = 0_u32;
        // SAFETY: the list holds `ids.len()` ids and the count is one u32.
        let listed =
            unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if listed != CGError::Success {
            return Vec::new();
        }
        ids.into_iter().take(count as usize).collect()
    }

    /// Active CoreGraphics displays in the exact order FFmpeg's `avfoundation`
    /// demuxer (`CGGetActiveDisplayList`) numbers `Capture screen 0..N-1`.
    ///
    /// Distinct from [`online_display_ids`] (`CGGetOnlineDisplayList`) and
    /// `SCShareableContent.displays`: mirrored secondary displays are not
    /// active, and `SCShareableContent` does not promise the same ordering.
    /// Returns `None` if CoreGraphics fails or the count shifts mid-query.
    pub(crate) fn active_display_ids() -> Option<Vec<CGDirectDisplayID>> {
        let mut expected = 0_u32;
        // SAFETY: null buffer with max_displays=0 queries the active count.
        let counted = unsafe { CGGetActiveDisplayList(0, std::ptr::null_mut(), &mut expected) };
        if counted != CGError::Success {
            return None;
        }
        if expected == 0 {
            return Some(Vec::new());
        }
        let mut ids = vec![0_u32; expected as usize];
        let mut actual = 0_u32;
        // SAFETY: `ids` holds `expected` elements for `CGGetActiveDisplayList`.
        let listed = unsafe { CGGetActiveDisplayList(expected, ids.as_mut_ptr(), &mut actual) };
        if listed != CGError::Success || actual != expected {
            return None;
        }
        ids.truncate(actual as usize);
        Some(ids)
    }

    /// Every display macOS has online (plan 213 F3), mirrored ones included.
    pub(crate) fn display_facts() -> Vec<DisplayFacts> {
        let ids = online_display_ids();
        if ids.is_empty() {
            return Vec::new();
        }
        let names = display_names();
        let main = CGMainDisplayID();
        ids.iter()
            .map(|&id| {
                let bounds = CGDisplayBounds(id);
                let (pixel_width, pixel_height) = display_capture_dimensions(
                    id,
                    bounds.size.width.max(0.0) as u32,
                    bounds.size.height.max(0.0) as u32,
                );
                let mirrors = CGDisplayMirrorsDisplay(id);
                DisplayFacts {
                    id,
                    uuid: display_uuid(id),
                    name: names.get(&id).cloned(),
                    frame: DisplayFrame {
                        x: bounds.origin.x,
                        y: bounds.origin.y,
                        width: bounds.size.width,
                        height: bounds.size.height,
                    },
                    pixel_width,
                    pixel_height,
                    scale: if bounds.size.width > 0.0 {
                        f64::from(pixel_width) / bounds.size.width
                    } else {
                        0.0
                    },
                    main: id == main,
                    mirrors: (mirrors != 0).then_some(mirrors),
                }
            })
            .collect()
    }

    fn screen_names(mtm: MainThreadMarker) -> HashMap<CGDirectDisplayID, String> {
        autoreleasepool(|_| {
            NSScreen::screens(mtm)
                .iter()
                .filter_map(|screen| {
                    let number = screen
                        .deviceDescription()
                        .objectForKey(ns_string!("NSScreenNumber"))?
                        .downcast::<NSNumber>()
                        .ok()?;
                    Some((
                        number.unsignedIntValue(),
                        screen.localizedName().to_string(),
                    ))
                })
                .collect()
        })
    }

    // SCK content is an immutable discovery snapshot. Access is serialized by
    // the cache lock; retaining keeps it alive beyond its completion callback.
    #[derive(Clone)]
    struct Content(Retained<SCShareableContent>);
    unsafe impl Send for Content {}
    static CONTENT: OnceLock<Mutex<Option<(Instant, Content)>>> = OnceLock::new();

    fn load_shareable_content() -> Result<Content, String> {
        let mut cache = CONTENT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some((at, content)) = cache.as_ref()
            && at.elapsed() < Duration::from_secs(1)
        {
            return Ok(content.clone());
        }
        *cache = None;
        if !screen_capture_access_granted() {
            return Err(screen_capture_permission_message());
        }
        for attempt in 0..2 {
            let (tx, rx) = mpsc::channel();
            let handler = RcBlock::new(
                move |content: *mut SCShareableContent, error: *mut NSError| {
                    let result = if !error.is_null() {
                        Err(error_description(error))
                    } else {
                        unsafe { Retained::retain(content) }
                            .map(Content)
                            .ok_or_else(|| {
                                "ScreenCaptureKit returned no shareable content.".to_string()
                            })
                    };
                    let _ = tx.send(result);
                },
            );
            unsafe {
                SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &handler);
            }
            match rx.recv_timeout(SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT) {
                Ok(Ok(content)) => {
                    *cache = Some((Instant::now(), content.clone()));
                    return Ok(content);
                }
                Ok(Err(error)) => return Err(error),
                Err(_) if attempt == 0 => continue,
                Err(_) => {
                    return Err(
                        "ScreenCaptureKit discovery timed out after two attempts.".to_string()
                    );
                }
            }
        }
        unreachable!()
    }

    /// Plan 210 S3: the discovery snapshot the listing or the resolver loaded
    /// within the last second, for a capture swap that follows them; `None`
    /// makes the caller load its own.
    pub(crate) fn recent_shareable_content() -> Option<Retained<SCShareableContent>> {
        let cache = CONTENT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        cache
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(1))
            .map(|(_, content)| content.0.clone())
    }

    pub fn resolve_app_window(
        params: &ResolveAppWindowParams,
    ) -> Result<ResolveAppWindowResult, String> {
        let content = load_shareable_content()?;
        let running = unsafe { content.0.applications() }
            .iter()
            .any(|a| unsafe { a.bundleIdentifier() }.to_string() == params.bundle_id);
        let windows = ordered_app_windows(&content)?;
        Ok(select_app_window(params, running, &windows))
    }

    /// What the window server says about `windows` now, and only those.
    fn describe_windows(windows: &[u32]) -> Option<CFRetained<objc2_core_foundation::CFArray>> {
        use objc2_core_foundation::CFArray;
        use objc2_core_graphics::CGWindowListCreateDescriptionFromArray;

        // The array holds the window numbers themselves, not objects: no
        // callbacks (`CGWindowListCreateDescriptionFromArray`).
        let mut numbers: Vec<*const std::ffi::c_void> =
            windows.iter().map(|id| *id as usize as *const _).collect();
        // SAFETY: `numbers` holds `numbers.len()` pointer-sized values, which
        // CFArray copies and, without callbacks, never dereferences.
        let asked = unsafe {
            CFArray::new(
                None,
                numbers.as_mut_ptr(),
                numbers.len() as isize,
                std::ptr::null(),
            )
        }?;
        // SAFETY: an array of CGWindowIDs, as the call asks for.
        unsafe { CGWindowListCreateDescriptionFromArray(Some(&asked)) }
    }

    /// A described window's place, in screen points.
    fn described_place(
        window: &objc2_foundation::NSDictionary<NSString, objc2::runtime::AnyObject>,
    ) -> Option<crate::protected_windows::Rect> {
        use objc2::runtime::AnyObject;
        use objc2_foundation::NSDictionary;

        let bounds = window
            .objectForKey(ns_string!("kCGWindowBounds"))
            .and_then(|value| value.downcast::<NSDictionary>().ok())?;
        let side = |name: &NSString| -> Option<f64> {
            // SAFETY: a CGRect's dictionary: four strings to numbers.
            let bounds = unsafe {
                &*(objc2::rc::Retained::as_ptr(&bounds) as *const NSDictionary<NSString, AnyObject>)
            };
            bounds
                .objectForKey(name)?
                .downcast::<NSNumber>()
                .ok()
                .map(|value| value.doubleValue())
        };
        Some((
            side(ns_string!("X"))?,
            side(ns_string!("Y"))?,
            side(ns_string!("Width"))?,
            side(ns_string!("Height"))?,
        ))
    }

    /// Where a window is at this moment, or `None` when it is gone.
    pub(crate) fn window_place(window_id: u32) -> Option<crate::protected_windows::Rect> {
        use objc2::runtime::AnyObject;
        use objc2_foundation::NSDictionary;

        let list = describe_windows(&[window_id])?;
        if list.count() == 0 {
            return None;
        }
        // SAFETY: the index is within the array.
        let described = unsafe { list.value_at_index(0) };
        if described.is_null() {
            return None;
        }
        // SAFETY: as in `window_presence`: toll-free bridged dictionaries.
        described_place(unsafe { &*(described as *const NSDictionary<NSString, AnyObject>) })
    }

    /// One `CGWindowListCopyWindowInfo(kCGWindowListOptionAll)` pass. The
    /// on-screen-only and including-window options both drop a minimized or
    /// hidden window (probed 2026-11-06), so the whole list is scanned for
    /// the id; it is a few hundred small dictionaries.
    /// Whether any of `windows` is on screen on any of `displays`. Asks the
    /// window server about those windows only. Whatever it can't say counts
    /// as yes: the caller holds a frame rather than show one.
    pub(crate) fn windows_on_displays(windows: &[u32], displays: &[u32]) -> bool {
        use objc2::runtime::AnyObject;
        use objc2_core_graphics::CGDisplayBounds;
        use objc2_foundation::NSDictionary;

        use crate::protected_windows::{Rect, rects_overlap};

        if displays.is_empty() {
            return true;
        }
        let Some(list) = describe_windows(windows) else {
            return true;
        };
        let displays: Vec<Rect> = displays
            .iter()
            .map(|id| {
                let bounds = CGDisplayBounds(*id);
                (
                    bounds.origin.x,
                    bounds.origin.y,
                    bounds.size.width,
                    bounds.size.height,
                )
            })
            .collect();
        for index in 0..list.count() {
            // SAFETY: the index is within the array.
            let described = unsafe { list.value_at_index(index) };
            if described.is_null() {
                return true;
            }
            // SAFETY: as in `window_presence`: toll-free bridged dictionaries.
            let window = unsafe { &*(described as *const NSDictionary<NSString, AnyObject>) };
            // The key is present (true) only while the window is on screen.
            let on_screen = window
                .objectForKey(ns_string!("kCGWindowIsOnscreen"))
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .is_some_and(|value| value.boolValue());
            if !on_screen {
                continue;
            }
            let place = described_place(window);
            let Some(place) = place else {
                return true;
            };
            if displays.iter().any(|display| {
                display.2 <= 0.0 || display.3 <= 0.0 || rects_overlap(place, *display)
            }) {
                return true;
            }
        }
        false
    }

    pub(crate) fn window_presence(window_id: u32) -> WindowPresence {
        use objc2::runtime::AnyObject;
        use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
        use objc2_foundation::NSDictionary;
        let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll, 0) else {
            // The window server answered nothing: treat the window as out of
            // sight rather than closed, so nothing is torn down on a hiccup.
            return WindowPresence::OffScreen {
                name: "The window".to_string(),
            };
        };
        for index in 0..list.count() {
            // CFDictionary/NSDictionary are toll-free bridged. The values are
            // NSNumber (kCGWindowNumber, kCGWindowIsOnscreen) and NSString
            // (kCGWindowOwnerName, kCGWindowName).
            let dict = unsafe {
                &*(list.value_at_index(index) as *const NSDictionary<NSString, AnyObject>)
            };
            let number = dict
                .objectForKey(ns_string!("kCGWindowNumber"))
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map(|value| value.unsignedIntValue());
            if number != Some(window_id) {
                continue;
            }
            let owner = dict
                .objectForKey(ns_string!("kCGWindowOwnerName"))
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|value| value.to_string());
            let title = dict
                .objectForKey(ns_string!("kCGWindowName"))
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|value| value.to_string());
            let name = window_presence_name(owner.as_deref(), title.as_deref());
            // The key is present (true) only while the window is on screen.
            let on_screen = dict
                .objectForKey(ns_string!("kCGWindowIsOnscreen"))
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .is_some_and(|value| value.boolValue());
            return if on_screen {
                WindowPresence::OnScreen { name }
            } else {
                WindowPresence::OffScreen { name }
            };
        }
        WindowPresence::Gone
    }

    fn ordered_app_windows(content: &Content) -> Result<Vec<AppWindow>, String> {
        // CGWindowListCopyWindowInfo supplies documented front-to-back order;
        // SCShareableContent.windows does not promise a z-order.
        use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
        use objc2_foundation::{NSDictionary, NSNumber};
        let order = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0)
            .ok_or_else(|| "Could not read on-screen window order.".to_string())?;
        let mut ids = Vec::new();
        for i in 0..order.count() {
            // CFDictionary/NSDictionary are toll-free bridged. CG's documented
            // kCGWindowNumber value is an NSNumber.
            let dict =
                unsafe { &*(order.value_at_index(i) as *const NSDictionary<NSString, NSNumber>) };
            if let Some(id) = dict.objectForKey(&NSString::from_str("kCGWindowNumber")) {
                ids.push(id.unsignedIntValue());
            }
        }
        let mut windows: Vec<_> = unsafe { content.0.windows() }
            .iter()
            .filter_map(|w| {
                let app = window_application(&w)?;
                let frame = unsafe { w.frame() };
                let title = window_title(&w).unwrap_or_default();
                Some(AppWindow {
                    pid: app.pid,
                    id: unsafe { w.windowID() },
                    protected: is_protected_notes_window(&app, &title, unsafe { libc::getppid() }),
                    bundle_id: app.bundle_id,
                    app_name: app.name,
                    title,
                    width: frame.size.width.max(0.0) as u32,
                    height: frame.size.height.max(0.0) as u32,
                    layer: unsafe { w.windowLayer() },
                    on_screen: unsafe { w.isOnScreen() } && ids.contains(&unsafe { w.windowID() }),
                })
            })
            .collect();
        windows.sort_by_key(|w| ids.iter().position(|id| *id == w.id).unwrap_or(usize::MAX));
        Ok(windows)
    }

    pub fn app_previews(params: AppPreviewsParams) -> Result<Vec<AppPreview>, String> {
        use objc2::{AnyThread, msg_send, runtime::AnyClass};
        use objc2_screen_capture_kit::{SCContentFilter, SCStreamConfiguration};
        let content = load_shareable_content()?;
        let windows = ordered_app_windows(&content)?;
        let mut apps = build_app_previews(&windows, unsafe { libc::getppid() });
        // The class does not exist before macOS 14. Never send a newer selector there.
        let Some(manager) = AnyClass::get(c"SCScreenshotManager") else {
            return Ok(apps);
        };
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut pending = Vec::new();
        for (index, app) in apps.iter().enumerate() {
            let Some(id) = app
                .front_window_id
                .as_deref()
                .and_then(parse_screencapturekit_window_id)
            else {
                continue;
            };
            let Some(window) = (unsafe { content.0.windows() })
                .iter()
                .find(|w| unsafe { w.windowID() } == id)
            else {
                continue;
            };
            let frame = unsafe { window.frame() };
            let (width, height) = preview_size(
                frame.size.width.max(1.0) as u32,
                frame.size.height.max(1.0) as u32,
                params.max_width,
            );
            let (tx, rx) = mpsc::channel();
            let handler = RcBlock::new(
                move |image: *mut objc2_core_graphics::CGImage, error: *mut NSError| {
                    // Encode inside the completion: the borrowed CGImage lives only for this call.
                    let result = if image.is_null() || !error.is_null() {
                        None
                    } else {
                        unsafe { screenshot_jpeg(image) }.and_then(|bytes| preview_data_url(&bytes))
                    };
                    let _ = tx.send(result);
                },
            );
            unsafe {
                let filter = SCContentFilter::initWithDesktopIndependentWindow(
                    SCContentFilter::alloc(),
                    &window,
                );
                let config = SCStreamConfiguration::new();
                config.setWidth(width as usize);
                config.setHeight(height as usize);
                config.setShowsCursor(false);
                let _: () = msg_send![manager, captureImageWithFilter: &*filter, configuration: &*config, completionHandler: &*handler];
            }
            pending.push((index, width, height, rx));
        }
        for (index, width, height, rx) in pending {
            if let Ok(Some(picture)) =
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                apps[index].picture = Some(picture);
                apps[index].width = Some(width);
                apps[index].height = Some(height);
            }
        }
        Ok(apps)
    }

    pub(super) fn scene_pictures(
        params: &ScenePicturesParams,
        privacy: &std::sync::Arc<crate::screen_privacy::ScreenPrivacyGate>,
        start: crate::screen_privacy::ScreenPrivacyView,
    ) -> Result<ScenePicturesResult, String> {
        scene_pictures_with_concurrency(params, privacy, start, 3)
    }

    fn scene_pictures_with_concurrency(
        params: &ScenePicturesParams,
        privacy: &std::sync::Arc<crate::screen_privacy::ScreenPrivacyGate>,
        start: crate::screen_privacy::ScreenPrivacyView,
        concurrency: usize,
    ) -> Result<ScenePicturesResult, String> {
        use base64::Engine;
        use objc2::{AnyThread, msg_send, runtime::AnyClass};
        use objc2_foundation::NSArray;
        use objc2_screen_capture_kit::{SCContentFilter, SCStreamConfiguration};
        let mut result =
            ScenePicturesResult::unavailable(params.targets.clone(), "source-unavailable");
        let Some(manager) = AnyClass::get(c"SCScreenshotManager") else {
            return Ok(ScenePicturesResult::unavailable(
                params.targets.clone(),
                "unsupported",
            ));
        };
        let content = load_shareable_content()?;
        let windows = ordered_app_windows(&content)?;
        let apps = build_app_previews(&windows, unsafe { libc::getppid() });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut pending = std::collections::VecDeque::new();
        let collect = |(index, rx): (usize, mpsc::Receiver<Option<String>>),
                       result: &mut ScenePicturesResult| {
            result.pictures[index].outcome =
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Some(jpeg)) => ScenePictureOutcome::JpegBase64(jpeg),
                    _ => ScenePictureOutcome::Unavailable("screenshot-unavailable".into()),
                };
        };
        for (index, target) in params.targets.iter().enumerate() {
            if pending.len() >= concurrency.max(1) {
                collect(pending.pop_front().unwrap(), &mut result);
            }
            // A timed-out operation can still be running in WindowServer.
            // Stop dispatching so timeouts never turn the bound into a burst.
            if Instant::now() >= deadline || !scene_pictures_admitted(start, privacy.view()) {
                break;
            }
            let window_id = match target {
                ScenePictureTarget::App { bundle_id } => apps
                    .iter()
                    .find(|app| &app.bundle_id == bundle_id)
                    .and_then(|app| app.front_window_id.as_deref())
                    .and_then(parse_screencapturekit_window_id),
                ScenePictureTarget::Window { window_id } => {
                    parse_screencapturekit_window_id(window_id)
                }
                ScenePictureTarget::Display { .. } => None,
            };
            let selected = if let ScenePictureTarget::Display { screen_id } = target {
                parse_screencapturekit_display_id(screen_id).and_then(|id| {
                    let display = unsafe { content.0.displays() }
                        .iter()
                        .find(|display| unsafe { display.displayID() } == id)?;
                    let frame = unsafe { display.frame() };
                    Some((
                        unsafe {
                            SCContentFilter::initWithDisplay_excludingWindows(
                                SCContentFilter::alloc(),
                                &display,
                                &NSArray::new(),
                            )
                        },
                        frame.size.width,
                        frame.size.height,
                    ))
                })
            } else {
                window_id.and_then(|id| {
                    // Apply the same own-window/protected-window exclusions as app previews.
                    windows.iter().find(|window| {
                        window.id == id
                            && !window.protected
                            && window.pid != unsafe { libc::getppid() }
                            && window.pid != std::process::id() as i32
                            && window.bundle_id != "dev.theorcdev.videorc"
                            && !is_foreign_session_window_app(Some(&window.app_name))
                    })?;
                    let window = unsafe { content.0.windows() }
                        .iter()
                        .find(|window| unsafe { window.windowID() } == id)?;
                    let frame = unsafe { window.frame() };
                    if !scene_picture_window_admitted(
                        &window_presence(id),
                        crate::preview_screen::window_frame_is_capturable(&frame),
                    ) {
                        return None;
                    }
                    Some((
                        unsafe {
                            SCContentFilter::initWithDesktopIndependentWindow(
                                SCContentFilter::alloc(),
                                &window,
                            )
                        },
                        frame.size.width,
                        frame.size.height,
                    ))
                })
            };
            let Some((filter, width, height)) = selected else {
                continue;
            };
            let (width, height) = scene_picture_size(
                width.max(1.0) as u32,
                height.max(1.0) as u32,
                params.max_width,
            );
            let (tx, rx) = mpsc::channel();
            let gate = privacy.clone();
            let handler = RcBlock::new(
                move |image: *mut objc2_core_graphics::CGImage, error: *mut NSError| {
                    let jpeg = if !scene_pictures_admitted(start, gate.view())
                        || image.is_null()
                        || !error.is_null()
                    {
                        None
                    } else {
                        unsafe { screenshot_jpeg(image) }
                            .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
                    };
                    let _ = tx.send(jpeg);
                },
            );
            // Limit outstanding WindowServer work independently of the running capture.
            if !scene_pictures_admitted(start, privacy.view()) {
                break;
            }
            unsafe {
                let config = SCStreamConfiguration::new();
                config.setWidth(width as usize);
                config.setHeight(height as usize);
                config.setShowsCursor(false);
                let _: () = msg_send![manager, captureImageWithFilter: &*filter, configuration: &*config, completionHandler: &*handler];
            }
            pending.push_back((index, rx));
        }
        for item in pending {
            collect(item, &mut result);
        }
        Ok(result)
    }

    #[cfg(test)]
    #[test]
    #[ignore = "requires macOS Screen Recording permission; measures ten real SCK pictures"]
    fn scene_pictures_ten_picture_timing() -> Result<(), String> {
        let content = load_shareable_content().expect("Screen Recording grant required");
        let windows = ordered_app_windows(&content).unwrap();
        let apps = build_app_previews(&windows, unsafe { libc::getppid() });
        let mut targets: Vec<_> = apps
            .iter()
            .filter(|app| app.front_window_id.is_some())
            .map(|app| ScenePictureTarget::App {
                bundle_id: app.bundle_id.clone(),
            })
            .collect();
        targets.extend(
            apps.iter()
                .filter_map(|app| app.front_window_id.clone())
                .map(|window_id| ScenePictureTarget::Window { window_id }),
        );
        targets.extend(unsafe { content.0.displays() }.iter().map(|display| {
            ScenePictureTarget::Display {
                screen_id: format!("screen:screencapturekit:{}", unsafe { display.displayID() }),
            }
        }));
        if targets.is_empty() {
            return Err("no picture targets available".into());
        }
        let distinct = targets.len().min(10);
        let targets: Vec<_> = targets.into_iter().cycle().take(10).collect();
        let gate = std::sync::Arc::new(crate::screen_privacy::ScreenPrivacyGate::default());
        // Target discovery is setup; force the first measured batch to rediscover.
        *CONTENT
            .get()
            .unwrap()
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        let measure = |phase: &str, run: usize, concurrency: usize| -> Result<f64, String> {
            let started = Instant::now();
            let start = gate.view();
            let result = scene_pictures_with_concurrency(
                &ScenePicturesParams {
                    targets: targets.clone(),
                    max_width: Some(240),
                },
                &gate,
                start,
                concurrency,
            )?
            .guard_privacy(start, gate.view());
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            let available = result
                .pictures
                .iter()
                .filter(|picture| matches!(picture.outcome, ScenePictureOutcome::JpegBase64(_)))
                .count();
            eprintln!(
                "scene_pictures phase={phase} run={run} concurrency={concurrency} count=10 distinct={distinct} available={available} width=240 elapsed_ms={elapsed:.3}"
            );
            Ok(elapsed)
        };
        let uptime = || {
            if let Ok(output) = std::process::Command::new("uptime").output() {
                eprintln!("{}", String::from_utf8_lossy(&output.stdout).trim());
            }
        };
        uptime();
        measure("cold", 1, 10)?;
        for concurrency in [10, 3] {
            uptime();
            let mut samples = Vec::new();
            for run in 1..=5 {
                samples.push(measure("warm", run, concurrency)?);
            }
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "scene_pictures summary concurrency={concurrency} n=5 p50_ms={:.3} p95_ms={:.3}",
                samples[2], samples[4]
            );
        }
        Ok(())
    }

    unsafe fn screenshot_jpeg(image: *mut objc2_core_graphics::CGImage) -> Option<Vec<u8>> {
        use objc2::{
            msg_send,
            runtime::{AnyClass, AnyObject},
        };
        use objc2_foundation::{NSDictionary, NSNumber};
        unsafe {
            let class = AnyClass::get(c"NSBitmapImageRep")?;
            let allocated: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            let bitmap: Option<Retained<AnyObject>> = msg_send![allocated, initWithCGImage: image];
            let bitmap = bitmap?;
            let properties = NSDictionary::from_slices(
                &[&*NSString::from_str("NSImageCompressionFactor")],
                &[&*NSNumber::new_f64(0.7)],
            );
            let data: Option<Retained<AnyObject>> =
                msg_send![&*bitmap, representationUsingType: 3usize, properties: &*properties];
            let data = data?;
            let length: usize = msg_send![&*data, length];
            if length == 0 || length > 1_500_000 {
                return None;
            }
            let bytes: *const std::ffi::c_void = msg_send![&*data, bytes];
            Some(std::slice::from_raw_parts(bytes.cast::<u8>(), length).to_vec())
        }
    }

    fn window_application(window: &SCWindow) -> Option<crate::protocol::DeviceApp> {
        let application = unsafe { window.owningApplication()? };
        let bundle_id = unsafe { application.bundleIdentifier() };
        let name = unsafe { application.applicationName() };
        Some(crate::protocol::DeviceApp {
            bundle_id: ns_string_to_string(&bundle_id)?,
            name: ns_string_to_string(&name)?,
            pid: unsafe { application.processID() },
        })
    }

    pub fn list_native_capture_sources() -> NativeCaptureSources {
        if !screen_capture_access_granted() {
            *CONTENT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
            return NativeCaptureSources {
                devices: vec![
                    Device {
                        app: None,
                        window_title: None,
                        display_uuid: None,
                        builtin: None,
                        only_known_display: None,
                        id: "screen:screencapturekit-permission".to_string(),
                        name: "Primary Display".to_string(),
                        kind: DeviceKind::Screen,
                        status: DeviceStatus::PermissionRequired,
                        detail: Some(screen_capture_permission_message()),
                        width: None,
                        height: None,
                    },
                    Device {
                        app: None,
                        window_title: None,
                        display_uuid: None,
                        builtin: None,
                        only_known_display: None,
                        id: "window:screencapturekit-permission".to_string(),
                        name: "Window Capture".to_string(),
                        kind: DeviceKind::Window,
                        status: DeviceStatus::PermissionRequired,
                        detail: Some(screen_capture_permission_message()),
                        width: None,
                        height: None,
                    },
                ],
                warnings: vec![screen_capture_permission_message()],
            };
        }

        match load_shareable_content() {
            Ok(content) => NativeCaptureSources {
                devices: unsafe { devices_from_shareable_content(&content.0) },
                warnings: Vec::new(),
            },
            Err(error) => {
                let status = permission_or_unavailable(&error);
                NativeCaptureSources {
                    devices: vec![
                        Device {
                            app: None,
                            window_title: None,
                            display_uuid: None,
                            builtin: None,
                            only_known_display: None,
                            id: "screen:screencapturekit-unavailable".to_string(),
                            name: "Primary Display".to_string(),
                            kind: DeviceKind::Screen,
                            status: status.clone(),
                            detail: Some(format!(
                                "ScreenCaptureKit display discovery failed: {error}"
                            )),
                            width: None,
                            height: None,
                        },
                        Device {
                            app: None,
                            window_title: None,
                            display_uuid: None,
                            builtin: None,
                            only_known_display: None,
                            id: "window:screencapturekit-unavailable".to_string(),
                            name: "Window Capture".to_string(),
                            kind: DeviceKind::Window,
                            status,
                            detail: Some(format!(
                                "ScreenCaptureKit window discovery failed: {error}"
                            )),
                            width: None,
                            height: None,
                        },
                    ],
                    warnings: vec![format!("ScreenCaptureKit source discovery failed: {error}")],
                }
            }
        }
    }

    // Preflight only (plan 203 S2). Device listing runs on every launch and
    // every refresh; a request here raised macOS's own Screen Recording
    // prompt before Videorc had explained anything. The in-place request now
    // lives in the app (`system:request-screen-access`), behind a button.
    fn screen_capture_access_granted() -> bool {
        CGPreflightScreenCaptureAccess()
    }

    fn screen_capture_permission_message() -> String {
        let target = std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "the Videorc capture helper".to_string());
        format!(
            "macOS Screen Recording permission is not granted for {target}. Grant Screen Recording permission to this capture helper, then quit and relaunch Videorc."
        )
    }

    unsafe fn devices_from_shareable_content(content: &SCShareableContent) -> Vec<Device> {
        let mut devices = Vec::new();
        let displays = unsafe { content.displays() };
        let names = if displays.count() > 0 {
            display_names()
        } else {
            HashMap::new()
        };
        for index in 0..displays.count() {
            let display = displays.objectAtIndex(index);
            let display_id = unsafe { display.displayID() };
            let logical_width = positive_i32_u32(unsafe { display.width() });
            let logical_height = positive_i32_u32(unsafe { display.height() });
            let (capture_width, capture_height) =
                display_capture_dimensions(display_id, logical_width, logical_height);
            let dimension_detail = display_dimension_detail(
                logical_width,
                logical_height,
                capture_width,
                capture_height,
            );
            devices.push(Device {
                app: None,
                window_title: None,
                display_uuid: display_uuid(display_id),
                builtin: None,
                only_known_display: None,
                id: format!("{SCREEN_CAPTUREKIT_PREFIX}{display_id}"),
                name: super::display_device_name(
                    index + 1,
                    names.get(&display_id).map(String::as_str),
                    (capture_width, capture_height),
                    CGDisplayMirrorsDisplay(display_id) != 0,
                ),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: Some(format!(
                    "Native ScreenCaptureKit display {display_id} ({dimension_detail}). Recording currently uses the FFmpeg fallback bridge."
                )),
                width: Some(capture_width),
                height: Some(capture_height),
            });
        }

        let windows = unsafe { content.windows() };
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            if !include_window(&window) {
                continue;
            }
            let window_id = unsafe { window.windowID() };
            let frame = unsafe { window.frame() };
            let app_name = window_application_name(&window);
            let title = window_title(&window);
            let name = window_name(app_name.as_deref(), title.as_deref(), window_id, index);
            let detail = match app_name {
                Some(app_name) => format!(
                    "Native ScreenCaptureKit window {window_id} from {app_name}. Recording currently uses the FFmpeg fallback bridge."
                ),
                None => format!(
                    "Native ScreenCaptureKit window {window_id}. Recording currently uses the FFmpeg fallback bridge."
                ),
            };

            devices.push(Device {
                app: window_application(&window),
                window_title: window_title(&window),
                display_uuid: None,
                builtin: None,
                only_known_display: None,
                id: format!("{WINDOW_CAPTUREKIT_PREFIX}{window_id}"),
                name,
                kind: DeviceKind::Window,
                status: DeviceStatus::Available,
                detail: Some(detail),
                width: Some(frame.size.width.round().max(1.0) as u32),
                height: Some(frame.size.height.round().max(1.0) as u32),
            });
        }

        if !devices
            .iter()
            .any(|device| device.kind == DeviceKind::Screen)
        {
            devices.push(Device {
                app: None,
                window_title: None,
                display_uuid: None,
                builtin: None,
                only_known_display: None,
                id: "screen:screencapturekit-missing".to_string(),
                name: "Primary Display".to_string(),
                kind: DeviceKind::Screen,
                status: DeviceStatus::PermissionRequired,
                detail: Some(
                    "ScreenCaptureKit did not return a display. macOS Screen Recording permission may be missing."
                        .to_string(),
                ),
                width: None,
                height: None,
            });
        }

        if !devices
            .iter()
            .any(|device| device.kind == DeviceKind::Window)
        {
            devices.push(Device {
                app: None,
                window_title: None,
                display_uuid: None,
                builtin: None,
                only_known_display: None,
                id: "window:screencapturekit-missing".to_string(),
                name: "Window Capture".to_string(),
                kind: DeviceKind::Window,
                status: DeviceStatus::Unavailable,
                detail: Some("ScreenCaptureKit did not return any on-screen windows.".to_string()),
                width: None,
                height: None,
            });
        }

        devices
    }

    fn include_window(window: &SCWindow) -> bool {
        let is_on_screen = unsafe { window.isOnScreen() };
        let layer = unsafe { window.windowLayer() };
        let title = window_title(window);
        let app_name = window_application_name(window);

        if let Some(app) = window_application(window)
            && is_protected_notes_window(&app, title.as_deref().unwrap_or_default(), unsafe {
                libc::getppid()
            })
        {
            return false;
        }
        super::should_include_window_metadata(
            is_on_screen,
            layer,
            title.as_deref(),
            app_name.as_deref(),
        )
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

    fn display_dimension_detail(
        logical_width: u32,
        logical_height: u32,
        capture_width: u32,
        capture_height: u32,
    ) -> String {
        if logical_width == capture_width && logical_height == capture_height {
            format!("{capture_width}x{capture_height}")
        } else {
            format!(
                "{capture_width}x{capture_height} backing pixels, {logical_width}x{logical_height} logical"
            )
        }
    }

    fn positive_i32_u32(value: isize) -> u32 {
        u32::try_from(value.max(1)).unwrap_or(u32::MAX)
    }

    fn positive_usize_u32(value: usize) -> Option<u32> {
        if value == 0 {
            None
        } else {
            Some(u32::try_from(value).unwrap_or(u32::MAX))
        }
    }

    fn window_name(
        app_name: Option<&str>,
        title: Option<&str>,
        window_id: u32,
        index: usize,
    ) -> String {
        match (app_name, title) {
            (Some(app_name), Some(title)) if !app_name.is_empty() && !title.is_empty() => {
                format!("{app_name} - {title}")
            }
            (Some(app_name), _) if !app_name.is_empty() => app_name.to_string(),
            (_, Some(title)) if !title.is_empty() => title.to_string(),
            _ => format!("Window {} ({window_id})", index + 1),
        }
    }

    fn window_title(window: &SCWindow) -> Option<String> {
        let title = unsafe { window.title()? };
        ns_string_to_string(&title)
    }

    fn window_application_name(window: &SCWindow) -> Option<String> {
        let application = unsafe { window.owningApplication()? };
        let name = unsafe { application.applicationName() };
        ns_string_to_string(&name)
    }

    fn ns_string_to_string(value: &NSString) -> Option<String> {
        let value = value.to_string();
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    fn error_description(error: *mut NSError) -> String {
        // SAFETY: The NSError pointer is provided by ScreenCaptureKit for this callback.
        let description = unsafe { (&*error).localizedDescription() };
        let description = description.to_string();
        if description.trim().is_empty() {
            "Unknown ScreenCaptureKit error.".to_string()
        } else {
            description
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_pictures_window_guard_rejects_stale_closed_and_disconnected_windows() {
        let displays = [(0.0, 0.0, 1512.0, 982.0)];
        let live = WindowPresence::OnScreen {
            name: "Window".into(),
        };
        for (frame, expected) in [
            ((100.0, 100.0, 800.0, 600.0), true),
            ((1600.0, 0.0, 800.0, 600.0), false),
            ((0.0, 0.0, 0.0, 600.0), false),
            ((f64::NAN, 0.0, 800.0, 600.0), false),
            ((0.0, 0.0, f64::INFINITY, 600.0), false),
        ] {
            let geometry = crate::preview_screen::window_rect_is_capturable(frame, displays);
            assert_eq!(scene_picture_window_admitted(&live, geometry), expected);
        }
        assert!(!scene_picture_window_admitted(&WindowPresence::Gone, true));
        assert!(!scene_picture_window_admitted(
            &WindowPresence::OffScreen {
                name: "Window".into()
            },
            true
        ));
        assert!(!crate::preview_screen::window_rect_is_capturable(
            (0.0, 0.0, 800.0, 600.0),
            []
        ));
    }

    #[test]
    fn scene_pictures_fixture_parses_all_targets_and_omits_absent_fields() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/scene-pictures.json"
        ))
        .unwrap();
        let params: ScenePicturesParams =
            serde_json::from_value(fixture["params"].clone()).unwrap();
        assert!(params.valid());
        assert_eq!(scene_picture_size(1920, 1080, None), (240, 135));
        assert_eq!(scene_picture_size(1920, 1080, Some(32)), (32, 18));
        assert!(matches!(params.targets[0], ScenePictureTarget::App { .. }));
        assert!(matches!(
            params.targets[1],
            ScenePictureTarget::Window { .. }
        ));
        assert!(matches!(
            params.targets[2],
            ScenePictureTarget::Display { .. }
        ));
        assert_eq!(serde_json::to_value(&params).unwrap(), fixture["params"]);
        let mut result =
            ScenePicturesResult::unavailable(params.targets.clone(), "source-unavailable");
        result.pictures[0].outcome = ScenePictureOutcome::JpegBase64("/9j/4AAQ".into());
        result.pictures[2].outcome = ScenePictureOutcome::JpegBase64("/9j/4AAQ".into());
        result.elapsed_ms = 42.5;
        assert_eq!(serde_json::to_value(result).unwrap(), fixture["result"]);
        for reason in ["hidden", "unsupported"] {
            assert_eq!(
                serde_json::to_value(ScenePicturesResult::unavailable(
                    params.targets.clone(),
                    reason
                ))
                .unwrap(),
                fixture[reason]
            );
        }
        for bad in [
            serde_json::json!({"targets":[{"kind":"none"}]}),
            serde_json::json!({"targets":[{"kind":"app","bundleId":"a","extra":true}]}),
        ] {
            assert!(serde_json::from_value::<ScenePicturesParams>(bad).is_err());
        }
        assert!(
            !ScenePicturesParams {
                targets: vec![],
                max_width: Some(0)
            }
            .valid()
        );
    }

    #[test]
    fn scene_pictures_refuse_hide_and_discard_a_hide_show_during_capture() {
        use crate::screen_privacy::ScreenPrivacyGate;
        let gate = std::sync::Arc::new(ScreenPrivacyGate::default());
        let start = gate.view();
        assert!(scene_pictures_admitted(start, gate.view()));
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "now".into());
        assert!(!scene_pictures_admitted(start, gate.view()));
        let params = ScenePicturesParams {
            targets: vec![ScenePictureTarget::App {
                bundle_id: "test.app".into(),
            }],
            max_width: None,
        };
        let result = scene_pictures(params, gate.clone()).unwrap();
        assert_eq!(result.hidden, Some(true));
        assert!(
            matches!(&result.pictures[0].outcome, ScenePictureOutcome::Unavailable(reason) if reason == "hidden")
        );
        let mut pending = ScenePicturesResult::unavailable(
            vec![ScenePictureTarget::Display {
                screen_id: "screen:screencapturekit:1".into(),
            }],
            "source-unavailable",
        );
        pending.pictures[0].outcome = ScenePictureOutcome::JpegBase64("/9j/4AAQ".into());
        let refused = pending.guard_privacy(start, gate.view());
        let serialized = serde_json::to_value(refused).unwrap();
        assert_eq!(serialized["hidden"], true);
        assert!(serialized["pictures"][0].get("jpegBase64").is_none());
        gate.show();
        assert!(!scene_pictures_admitted(start, gate.view()));
        assert!(scene_pictures_admitted(gate.view(), gate.view()));
    }

    #[test]
    fn window_presence_copy_names_the_window_and_never_an_id() {
        let name = window_presence_name(Some("Fixture Alpha"), Some("Alpha"));
        assert_eq!(name, "Fixture Alpha - Alpha");
        assert_eq!(window_presence_name(Some(" Notes "), None), "Notes");
        assert_eq!(window_presence_name(None, Some("Untitled")), "Untitled");
        assert_eq!(window_presence_name(None, Some("  ")), "The window");
        let record = WindowPresence::out_of_sight_start_message(&name);
        assert_eq!(
            record,
            "Fixture Alpha - Alpha is minimized, hidden or on another desktop. Bring it back, then try again."
        );
        assert_eq!(
            WindowPresence::closed_message(),
            "The window you picked was closed. Pick it again in Sources."
        );
        assert_eq!(
            WindowPresence::out_of_sight_paused_message(&name),
            "Fixture Alpha - Alpha is minimized, hidden or on another desktop. The picture is paused until it's back."
        );
        assert_eq!(
            WindowPresence::back_message(&name),
            "Fixture Alpha - Alpha is back. The picture is moving again."
        );
        for copy in [
            record,
            WindowPresence::closed_message(),
            WindowPresence::out_of_sight_paused_message(&name),
        ] {
            assert!(!copy.contains("screencapturekit"), "{copy}");
            assert!(!copy.contains("SourceMissing"), "{copy}");
            assert!(!copy.contains("ScreenCaptureKit"), "{copy}");
        }
    }

    #[test]
    fn app_previews_group_count_front_and_exclusions() {
        let mut hidden = app_window(1);
        hidden.on_screen = false;
        let mut own = app_window(3);
        own.pid = 42;
        let mut notes = app_window(4);
        notes.protected = true;
        let mut palette = app_window(5);
        palette.layer = 1;
        let mut tiny = app_window(6);
        tiny.width = 399;
        let mut login = app_window(7);
        login.app_name = "loginwindow".into();
        login.bundle_id = "login.app".into();
        let apps = build_app_previews(
            &[
                own,
                hidden.clone(),
                app_window(2),
                notes,
                palette,
                tiny,
                login,
            ],
            42,
        );
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].window_count, 2);
        assert_eq!(
            apps[0].front_window_id.as_deref(),
            Some("window:screencapturekit:2")
        );
        assert_eq!(apps[0].front_window_title.as_deref(), Some("Window 2"));
        let minimized = build_app_previews(&[hidden], 42);
        assert_eq!(
            serde_json::to_value(&minimized[0]).unwrap(),
            serde_json::json!({"bundleId":"test.app", "name":"App", "pid":12345,"windowCount":1})
        );
        assert_eq!(
            serde_json::to_value(AppPreviewsParams::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn app_previews_scale_and_data_url_budget() {
        assert_eq!(preview_size(1920, 1080, None), (320, 180));
        assert_eq!(preview_size(800, 600, Some(1)), (160, 120));
        assert_eq!(preview_size(800, 600, Some(900)), (640, 480));
        assert_eq!(preview_size(200, 400, None), (200, 400));
        assert_eq!(preview_size(0, 0, None), (1, 1));
        assert_eq!(
            preview_data_url(&[0xff, 0xd8, 0xff]).unwrap(),
            "data:image/jpeg;base64,/9j/"
        );
        assert!(preview_data_url(&vec![0; 1_500_000]).is_none());
        assert!(preview_data_url(&vec![0; 1_499_980]).unwrap().len() <= 2_000_000);
    }

    fn app_window(id: u32) -> AppWindow {
        AppWindow {
            id,
            pid: 12345,
            bundle_id: "test.app".into(),
            app_name: "App".into(),
            title: format!("Window {id}"),
            width: 800,
            height: 600,
            layer: 0,
            on_screen: true,
            protected: false,
        }
    }

    fn resolve_params() -> ResolveAppWindowParams {
        ResolveAppWindowParams {
            bundle_id: "test.app".into(),
            prefer_window_id: None,
            min_width: None,
            min_height: None,
        }
    }

    #[test]
    fn app_window_selection_z_order_floor_and_preference() {
        let mut params = resolve_params();
        let mut small = app_window(1);
        small.width = 399;
        let mut palette = app_window(2);
        palette.layer = 1;
        let windows = vec![small, palette, app_window(3), app_window(4)];
        let selected_id = |p: &ResolveAppWindowParams| match select_app_window(p, true, &windows) {
            ResolveAppWindowResult::Found { window_id, .. } => window_id,
            other => panic!("{other:?}"),
        };
        assert_eq!(selected_id(&params), "window:screencapturekit:3");
        params.prefer_window_id = Some("window:screencapturekit:4".into());
        assert_eq!(selected_id(&params), "window:screencapturekit:4");
        for id in [1, 2, 99] {
            params.prefer_window_id = Some(format!("window:screencapturekit:{id}"));
            assert_eq!(selected_id(&params), "window:screencapturekit:3");
        }
        params.min_width = Some(399);
        params.min_height = Some(600);
        assert_eq!(selected_id(&params), "window:screencapturekit:1");
    }

    #[test]
    fn app_window_selection_reasons_and_exclusions() {
        let params = resolve_params();
        let unavailable = |running, windows: &[AppWindow], reason| {
            assert_eq!(
                select_app_window(&params, running, windows),
                ResolveAppWindowResult::Unavailable { ok: false, reason }
            )
        };
        unavailable(false, &[], AppWindowUnavailableReason::NotRunning);
        unavailable(true, &[], AppWindowUnavailableReason::NoWindow);
        let mut hidden = app_window(1);
        hidden.on_screen = false;
        unavailable(
            true,
            &[hidden.clone()],
            AppWindowUnavailableReason::Minimized,
        );
        let mut protected = app_window(2);
        protected.protected = true;
        let mut login = app_window(3);
        login.app_name = "loginwindow".into();
        unavailable(
            true,
            &[protected, login],
            AppWindowUnavailableReason::NoWindow,
        );
        let mut foreign = app_window(4);
        foreign.bundle_id = "other.app".into();
        unavailable(true, &[foreign], AppWindowUnavailableReason::NoWindow);
        let mut params = params.clone();
        params.prefer_window_id = Some("window:screencapturekit:1".into());
        assert!(
            matches!(select_app_window(&params, true, &[hidden, app_window(5)]), ResolveAppWindowResult::Found { window_id, .. } if window_id == "window:screencapturekit:5")
        );
        let mut short = app_window(6);
        short.height = 299;
        unavailable(true, &[short], AppWindowUnavailableReason::NoWindow);
    }

    #[test]
    fn app_window_notes_exclusion_identifies_the_host_without_hiding_other_apps() {
        use crate::protocol::DeviceApp;
        let mut app = DeviceApp {
            bundle_id: "com.github.Electron".into(),
            name: "Electron".into(),
            pid: 42,
        };
        assert!(is_protected_notes_window(&app, "Notes", 42));
        assert!(!is_protected_notes_window(&app, "Notes", 43));
        app.bundle_id = "dev.theorcdev.videorc".into();
        assert!(is_protected_notes_window(&app, "Notes", 43));
        assert!(!is_protected_notes_window(&app, "Editor", 42));
    }

    #[test]
    fn app_window_device_serialization_omits_absent_metadata() {
        let mut device = Device {
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            only_known_display: None,
            id: "screen:test".into(),
            name: "Screen".into(),
            kind: DeviceKind::Screen,
            status: DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        };
        assert_eq!(
            serde_json::to_value(resolve_params()).unwrap(),
            serde_json::json!({"bundleId":"test.app"})
        );
        assert_eq!(
            serde_json::to_value(select_app_window(&resolve_params(), false, &[])).unwrap(),
            serde_json::json!({"ok": false, "reason": "not-running"})
        );
        let absent = serde_json::to_value(&device).unwrap();
        assert_eq!(
            absent,
            serde_json::json!({"id":"screen:test", "name":"Screen", "kind":"screen", "status":"available"})
        );
        device.app = Some(crate::protocol::DeviceApp {
            bundle_id: "test.app".into(),
            name: "App".into(),
            pid: 42,
        });
        device.window_title = Some("Editor".into());
        device.display_uuid = Some("37D8832A-2D66-02CA-B9F7-8F30A301B230".into());
        let present = serde_json::to_value(device).unwrap();
        assert_eq!(
            present["app"],
            serde_json::json!({"bundleId":"test.app", "name":"App", "pid":42})
        );
        assert_eq!(present["windowTitle"], "Editor");
        assert_eq!(
            present["displayUuid"],
            "37D8832A-2D66-02CA-B9F7-8F30A301B230"
        );
        assert_eq!(
            serde_json::to_value(select_app_window(&resolve_params(), true, &[app_window(7)]))
                .unwrap(),
            serde_json::json!({"ok":true,"windowId":"window:screencapturekit:7","title":"Window 7","width":800,"height":600})
        );
    }

    #[test]
    fn displays_are_named_as_macos_names_them_with_their_pixel_size() {
        assert_eq!(
            display_device_name(1, Some("LG ULTRAWIDE"), (3440, 1440), false),
            "LG ULTRAWIDE · 3440 × 1440"
        );
        // Two of the same monitor keep the numbers macOS gives them.
        assert_eq!(
            display_device_name(2, Some(" DELL U2720Q (2) "), (3840, 2160), false),
            "DELL U2720Q (2) · 3840 × 2160"
        );
        assert_eq!(
            display_device_name(1, Some("Built-in Retina Display"), (3024, 1964), true),
            "Built-in Retina Display · 3024 × 1964 · mirrored"
        );
    }

    #[test]
    fn a_display_macos_gives_no_name_falls_back_to_its_place() {
        // AppKit did not answer in time, or no screen carried this id.
        assert_eq!(
            display_device_name(2, None, (1920, 1080), false),
            "Display 2 · 1920 × 1080"
        );
        assert_eq!(
            display_device_name(3, Some("   "), (2560, 1440), true),
            "Display 3 · 2560 × 1440 · mirrored"
        );
        // No size to give: the name alone.
        assert_eq!(
            display_device_name(1, Some("Projector"), (0, 0), false),
            "Projector"
        );
        assert_eq!(display_device_name(4, None, (1920, 0), false), "Display 4");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_display_uuid_reads_as_macos_writes_it() {
        let main = objc2_core_graphics::CGMainDisplayID();
        // A headless host may have no display to name.
        if let Some(uuid) = macos::display_uuid(main) {
            assert_eq!(uuid.len(), 36);
            assert_eq!(uuid, uuid.to_uppercase());
            assert!(uuid::Uuid::parse_str(&uuid).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_online_display_reports_its_facts_plan_213_f3() {
        let facts = display_facts();
        // A headless host may have no display online.
        assert!(facts.iter().filter(|display| display.main).count() <= 1);
        for display in &facts {
            assert!(
                display.pixel_width > 0 && display.pixel_height > 0,
                "{display:?}"
            );
            assert!(display.frame.width > 0.0 && display.frame.height > 0.0);
            assert!(display.scale > 0.0, "{display:?}");
            assert_eq!(display.uuid, macos::display_uuid(display.id));
            assert_ne!(display.mirrors, Some(display.id));
        }
    }

    #[test]
    fn parses_screencapturekit_source_ids() {
        assert_eq!(
            parse_screencapturekit_display_id("screen:screencapturekit:2"),
            Some(2)
        );
        assert_eq!(
            parse_screencapturekit_window_id("window:screencapturekit:42"),
            Some(42)
        );
        assert_eq!(
            parse_screencapturekit_display_id("screen:avfoundation:2"),
            None
        );
        assert_eq!(
            parse_screencapturekit_window_id("screen:screencapturekit:2"),
            None
        );
    }

    #[test]
    fn windows_output_dimensions_prefer_the_unscaled_display_mode() {
        // Field UHD 620 laptop at 150%: DesktopCoordinates read 1280x720 in
        // the DPI-unaware backend; Desktop Duplication delivered 1920x1080.
        assert_eq!(
            windows_output_native_dimensions(Some((1920, 1080)), (Some(1280), Some(720))),
            (Some(1920), Some(1080))
        );
        assert_eq!(
            windows_output_native_dimensions(None, (Some(1280), Some(720))),
            (Some(1280), Some(720))
        );
        assert_eq!(
            windows_output_native_dimensions(Some((0, 1080)), (Some(1920), Some(1080))),
            (Some(1920), Some(1080))
        );
    }

    #[test]
    fn callback_cadence_capability_distinguishes_continuous_and_damage_driven_sources() {
        assert!(ScreenCaptureCallbackCadence::Authoritative.is_authoritative());
        assert!(!ScreenCaptureCallbackCadence::DamageDriven.is_authoritative());
    }

    #[test]
    fn parses_windows_screen_source_ids() {
        assert_eq!(
            parse_windows_dxgi_source_id("screen:dxgi:00000000000003f1:2"),
            Some(WindowsDxgiSourceId {
                adapter_luid: 0x3f1,
                output_index: 2,
            })
        );
        assert_eq!(
            parse_windows_dxgi_output_index("screen:dxgi:00000000000003f1:2"),
            Some(2)
        );
        assert_eq!(parse_windows_dxgi_output_index("screen:dxgi::2"), None);
        assert_eq!(
            parse_windows_dxgi_output_index("screen:dxgi:not-a-luid-value:2"),
            None
        );
        assert_eq!(
            parse_windows_dxgi_output_index("screen:screencapturekit:2"),
            None
        );
        assert!(is_windows_gdigrab_desktop_screen_id(
            "screen:gdigrab:desktop"
        ));
        assert!(!is_windows_gdigrab_desktop_screen_id(
            "screen:dxgi:00000000000003f1:2"
        ));
    }

    #[test]
    fn formats_windows_dxgi_screen_device_ids() {
        assert_eq!(
            windows_dxgi_screen_device_id(0x0000_0000_0000_03f1, 2),
            "screen:dxgi:00000000000003f1:2"
        );
    }

    #[test]
    fn trims_utf16_null_terminated_windows_names() {
        let mut value = [0u16; 8];
        value[0] = 'D' as u16;
        value[1] = 'X' as u16;
        value[2] = 'G' as u16;
        value[3] = 'I' as u16;

        assert_eq!(utf16_z(&value).as_deref(), Some("DXGI"));
        assert_eq!(utf16_z(&[0, 0, 0]), None);
    }

    #[test]
    fn describes_windows_dxgi_display_detail() {
        assert_eq!(
            windows_dxgi_display_detail(Some("NVIDIA RTX"), r"\\.\DISPLAY1"),
            r"Windows DXGI output \\.\DISPLAY1 on NVIDIA RTX."
        );
        assert_eq!(
            windows_dxgi_display_detail(None, r"\\.\DISPLAY1"),
            r"Windows DXGI output \\.\DISPLAY1."
        );
    }

    #[test]
    fn windows_adapter_driver_identity_is_order_stable_and_driver_sensitive() {
        let integrated = WindowsAdapterDriverIdentity {
            adapter_luid: 0x0000_0001_0000_0002,
            vendor_id: 0x8086,
            device_id: 0x46a6,
            subsystem_id: 0x0000_0001,
            revision: 3,
            driver_version: 0x0001_0002_0003_0004,
        };
        let discrete = WindowsAdapterDriverIdentity {
            adapter_luid: 0x0000_0003_0000_0004,
            vendor_id: 0x10de,
            device_id: 0x2684,
            subsystem_id: 0x0000_0002,
            revision: 1,
            driver_version: 0x0005_0006_0007_0008,
        };
        let first =
            windows_adapter_driver_identity_material(vec![discrete.clone(), integrated.clone()])
                .unwrap();
        assert_eq!(
            first,
            windows_adapter_driver_identity_material(vec![integrated.clone(), discrete.clone()])
                .unwrap(),
            "DXGI enumeration order must not perturb a capability key"
        );

        let mut updated = discrete;
        updated.driver_version += 1;
        assert_ne!(
            first,
            windows_adapter_driver_identity_material(vec![integrated, updated]).unwrap(),
            "a driver update must invalidate cached GPU capability verdicts"
        );
        assert_eq!(windows_adapter_driver_identity_material(Vec::new()), None);
    }

    #[test]
    fn maps_permission_like_errors_to_permission_status() {
        assert_eq!(
            permission_or_unavailable("User denied Screen Recording permission"),
            DeviceStatus::PermissionRequired
        );
        assert_eq!(
            permission_or_unavailable("Window server returned no content"),
            DeviceStatus::Unavailable
        );
    }

    #[test]
    fn source_picker_keeps_named_on_screen_windows_across_layers() {
        assert!(should_include_window_metadata(
            true,
            0,
            Some("Editor"),
            Some("Code")
        ));
        assert!(should_include_window_metadata(
            true,
            7,
            None,
            Some("Browser")
        ));
        assert!(!should_include_window_metadata(
            false,
            0,
            Some("Editor"),
            Some("Code")
        ));
        assert!(!should_include_window_metadata(true, 0, None, None));
        assert!(!should_include_window_metadata(
            true,
            -1,
            Some("Desktop"),
            Some("Window Server")
        ));
    }

    #[test]
    fn source_picker_never_offers_foreign_session_windows() {
        // F-013: capturing the login window aborts the process inside SkyLight;
        // it must never be enumerable regardless of on-screen state or layer.
        assert!(!should_include_window_metadata(
            true,
            0,
            Some(""),
            Some("loginwindow")
        ));
        assert!(!should_include_window_metadata(
            true,
            7,
            Some("Login"),
            Some("LoginWindow")
        ));
        assert!(is_foreign_session_window_app(Some("loginwindow")));
        assert!(!is_foreign_session_window_app(Some("Code")));
        assert!(!is_foreign_session_window_app(None));
    }

    #[test]
    fn windows_dxgi_ddagrab_guard_refuses_missing_and_secondary_adapter_outputs() {
        let adapters = vec![
            DxgiAdapterOutputs {
                adapter_luid: 0x0000_0000_0000_0111,
                output_count: 2,
            },
            DxgiAdapterOutputs {
                adapter_luid: 0x0000_0000_0000_0222,
                output_count: 1,
            },
        ];

        assert_eq!(
            resolve_windows_dxgi_ddagrab_output(
                &adapters,
                WindowsDxgiSourceId {
                    adapter_luid: 0x111,
                    output_index: 0,
                }
            ),
            Ok(0)
        );
        assert_eq!(
            resolve_windows_dxgi_ddagrab_output(
                &adapters,
                WindowsDxgiSourceId {
                    adapter_luid: 0x111,
                    output_index: 1,
                }
            ),
            Ok(1)
        );
        // Unplugged output on adapter 0 refuses instead of guessing output 0.
        assert_eq!(
            resolve_windows_dxgi_ddagrab_output(
                &adapters,
                WindowsDxgiSourceId {
                    adapter_luid: 0x111,
                    output_index: 2,
                }
            ),
            Err(WindowsDdagrabResolveError::DisplayNotFound)
        );
        // Unknown adapter refuses instead of falling back to adapter 0.
        assert_eq!(
            resolve_windows_dxgi_ddagrab_output(
                &adapters,
                WindowsDxgiSourceId {
                    adapter_luid: 0x999,
                    output_index: 0,
                }
            ),
            Err(WindowsDdagrabResolveError::DisplayNotFound)
        );
        // Secondary GPU adapter refuses ddagrab fallback because ddagrab
        // opens adapter 0's output 0 (a different monitor).
        assert_eq!(
            resolve_windows_dxgi_ddagrab_output(
                &adapters,
                WindowsDxgiSourceId {
                    adapter_luid: 0x222,
                    output_index: 0,
                }
            ),
            Err(WindowsDdagrabResolveError::NonDefaultAdapter)
        );
    }
}

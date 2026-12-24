use crate::protocol::Device;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::protocol::DeviceKind;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use crate::protocol::DeviceStatus;

const NATIVE_CAMERA_PREFIX: &str = "camera:avfoundation-native:";

/// Adaptive camera step-down (2026-08-31, Cam Link 4K field diagnosis): true
/// 2160p over USB 3.0 is at the wire's physical ceiling (~497 MB/s
/// uncompressed 4:2:2 at 29.97fps) and collapses to a stable ~6fps fraction
/// under any bus variance — on a CLEAN machine (owner repro: fresh reboot,
/// nothing running, backend at 8% CPU). A same-format restart is useless; a
/// renegotiation ONE tier down (1080p) returns inside comfortable bandwidth.
/// The registry holds, per camera id, the negotiated dimensions of the last
/// start and an armed ceiling the next (re)start's format chooser honors.
pub const CAMERA_STEP_DOWN_CEILING: (u32, u32) = (1920, 1080);

#[derive(Debug, Default, Clone, Copy)]
struct CameraFormatAdaptiveState {
    negotiated: Option<(u32, u32)>,
    ceiling: Option<(u32, u32)>,
}

fn camera_adaptive_registry()
-> &'static std::sync::Mutex<std::collections::HashMap<String, CameraFormatAdaptiveState>> {
    static REGISTRY: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, CameraFormatAdaptiveState>>,
    > = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Record what a camera start actually negotiated (called on every start).
#[cfg(any(target_os = "macos", test))]
pub fn record_negotiated_camera_format(camera_id: &str, width: u32, height: u32) {
    let mut registry = camera_adaptive_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    registry
        .entry(camera_id.to_string())
        .or_default()
        .negotiated = Some((width, height));
}

/// The ceiling the format chooser must respect for this camera, if armed.
#[cfg(any(target_os = "macos", test))]
pub fn camera_format_ceiling(camera_id: &str) -> Option<(u32, u32)> {
    camera_adaptive_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(camera_id)
        .and_then(|state| state.ceiling)
}

/// Arm a one-tier step-down for this camera. Returns true only when the
/// camera's negotiated format exceeds the ceiling AND no ceiling was armed
/// yet — the caller restarts the camera exactly once on a true return; a
/// false return means a step-down is unavailable or already applied, so no
/// restart is warranted (restart-for-slowness stays banned).
pub fn arm_camera_step_down(camera_id: &str) -> bool {
    // Plan 255 D6, D7: the sender picks the SRT Camera's format; there is no
    // tier to step down to.
    if crate::srt_camera::is_srt_camera_id(camera_id) {
        return false;
    }
    let mut registry = camera_adaptive_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = registry.entry(camera_id.to_string()).or_default();
    if state.ceiling.is_some() {
        return false;
    }
    let Some((width, height)) = state.negotiated else {
        return false;
    };
    // The ceiling caps the capture's long side (`apply_camera_step_down_ceiling`
    // and the strict pick under it), so only a mode whose long side is above
    // the ceiling's has a tier to step down to. A portrait 1080x1920 mode or
    // a 4:3 1920x1440 one would be picked again: arming for it would only
    // restart the camera into the same format.
    let (ceiling_width, ceiling_height) = CAMERA_STEP_DOWN_CEILING;
    if width.max(height) <= ceiling_width.max(ceiling_height) {
        return false;
    }
    state.ceiling = Some(CAMERA_STEP_DOWN_CEILING);
    true
}

/// The capture box under an armed step-down ceiling. The ceiling is oriented
/// like the box, so a portrait canvas clamps to 1080x1920, not to a
/// 1080x1080 square.
#[cfg(any(target_os = "macos", test))]
pub fn apply_camera_step_down_ceiling(target: (u32, u32), ceiling: (u32, u32)) -> (u32, u32) {
    let (ceiling_width, ceiling_height) = orient_like(ceiling, target);
    (target.0.min(ceiling_width), target.1.min(ceiling_height))
}

/// `size`, turned to the orientation of `reference` (a square reference
/// keeps `size` as it is).
pub fn orient_like(size: (u32, u32), reference: (u32, u32)) -> (u32, u32) {
    let turned = (reference.0 > reference.1 && size.0 < size.1)
        || (reference.0 < reference.1 && size.0 > size.1);
    if turned { (size.1, size.0) } else { size }
}

/// The size a camera mode is captured at on a `canvas`: the mode's own
/// shape, its long side capped at the canvas's long side, never enlarged.
///
/// The capture box used to be the canvas rectangle itself, so a landscape
/// camera on a 1080x1920 canvas was captured at 1080x608 and its 9:16 crop
/// then scaled up about 3.2x. Keeping the camera's shape gives that crop
/// the camera's full 1080 rows. The compositor fits or covers each frame by
/// its own size, so the frame's shape never needs to match the canvas.
pub fn camera_capture_box(canvas: (u32, u32), source_width: u32, source_height: u32) -> (u32, u32) {
    let cap = canvas.0.max(canvas.1);
    let source_long = source_width.max(source_height);
    if source_width == 0 || source_height == 0 || cap == 0 || source_long <= cap {
        return (source_width, source_height);
    }
    // Rounded to the nearest pixel, as `fit_camera_source_in_target_box` does.
    let scale = |dimension: u32| {
        ((u64::from(dimension) * u64::from(cap) + u64::from(source_long) / 2)
            / u64::from(source_long))
        .clamp(1, u64::from(cap)) as u32
    };
    if source_width >= source_height {
        (cap, scale(source_height))
    } else {
        (scale(source_width), cap)
    }
}

/// The area of the largest canvas-shaped picture a camera mode yields once
/// it is captured (`camera_capture_box`), capped at the canvas's own area.
/// One rule for every platform's format pick: on a 1080x1920 canvas a 4:3
/// 1920x1440 mode is worth 810x1440 and 1920x1080 only 608x1080, and a 4K
/// mode, captured at 1920x1080, is worth no more than 1920x1080.
pub fn camera_mode_usable_pixels(canvas: (u32, u32), mode_width: u32, mode_height: u32) -> u64 {
    let (canvas_width, canvas_height) = (u64::from(canvas.0.max(1)), u64::from(canvas.1.max(1)));
    let (width, height) = camera_capture_box(canvas, mode_width, mode_height);
    let (width, height) = (u64::from(width), u64::from(height));
    let (usable_width, usable_height) = if width * canvas_height >= height * canvas_width {
        (height * canvas_width / canvas_height, height)
    } else {
        (width, width * canvas_height / canvas_width)
    };
    (usable_width * usable_height).min(canvas_width * canvas_height)
}

/// Whether a mode is bigger than the canvas's long side: it is captured
/// scaled down (`camera_capture_box`), so the camera, the wire and the decoder
/// carry pixels the capture throws away.
pub fn camera_mode_is_oversized(canvas: (u32, u32), mode_width: u32, mode_height: u32) -> bool {
    mode_width.max(mode_height) > canvas.0.max(canvas.1)
}

/// Whether oversized modes must give way to the modes within the canvas's
/// long side: some mode within it already reaches that long side, so the
/// camera can give the capture box its full long side natively. A 1080p
/// camera on a 1080x1920 canvas reaches it, so a 4:3 2592x1944, 4032x3024 or
/// 2160x3840 mode (more 9:16 picture once scaled down, but a 5-12 MP sensor
/// mode, wire and decode) never beats it. On a small canvas whose modes all
/// fall short (a 1280x720 canvas with only 640x360 below it) the smallest
/// covering oversized mode still wins.
///
/// Linux keeps every mode within the long side first instead
/// (`linux_v4l2_camera::choose_v4l2_mode`), so this is macOS and Windows only.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub fn camera_oversized_modes_give_way(
    canvas: (u32, u32),
    modes: impl IntoIterator<Item = (u32, u32)>,
) -> bool {
    let cap = canvas.0.max(canvas.1);
    modes
        .into_iter()
        .any(|(width, height)| width > 0 && height > 0 && width.max(height) == cap)
}

/// Clear an armed ceiling (a future explicit quality setting or camera swap).
/// Test-only: production never forgets a ceiling — the bus shortfall is a
/// property of the device+port, not of one session.
#[cfg(test)]
pub fn clear_camera_step_down(camera_id: &str) {
    let mut registry = camera_adaptive_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(state) = registry.get_mut(camera_id) {
        state.ceiling = None;
    }
}

const WINDOWS_DSHOW_CAMERA_PREFIX: &str = "camera:windows-dshow:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCameraDevices {
    pub devices: Vec<Device>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CameraFormatSummary {
    pub width: u32,
    pub height: u32,
    pub min_fps: f64,
    pub max_fps: f64,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub struct CameraFormatChoice {
    pub format: CameraFormatSummary,
    pub fallback_reason: Option<String>,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub enum NativeCameraPermission {
    Authorized,
    NotDetermined,
    Denied,
    Restricted,
    Unknown,
}

#[cfg(target_os = "macos")]
pub fn list_native_cameras() -> NativeCameraDevices {
    macos::list_native_cameras()
}

/// Ordered `uniqueID` list for `AVMediaTypeVideo` followed by `AVMediaTypeMuxed`,
/// matching the exact two queries FFmpeg's `libavdevice/avfoundation.m` concatenates
/// for video device indices `0 .. num_video_devices - 1`.
#[cfg(target_os = "macos")]
pub(crate) fn avfoundation_video_device_uids() -> Option<Vec<String>> {
    macos::avfoundation_video_device_uids()
}

#[cfg(target_os = "windows")]
pub fn list_native_cameras() -> NativeCameraDevices {
    windows_native::list_native_cameras()
}

/// Linux (L3): V4L2 capture nodes from sysfs.
#[cfg(target_os = "linux")]
pub fn list_native_cameras() -> NativeCameraDevices {
    use crate::camera_topology::{
        SysfsTopologyRoots, global_topology_cache, read_linux_v4l2_topology,
    };
    use crate::linux_v4l2_camera::{
        V4l2Roots, list_v4l2_cameras_sticky, node_access, parse_linux_v4l2_camera_id,
    };

    let devices = list_v4l2_cameras_sticky(&V4l2Roots::default(), node_access);
    let roots = SysfsTopologyRoots::default();
    let mut topologies = std::collections::HashMap::new();
    for device in &devices {
        if let Some(path) = parse_linux_v4l2_camera_id(&device.id) {
            let topo = read_linux_v4l2_topology(&roots, std::path::Path::new(&path));
            topologies.insert(device.id.clone(), topo.clone());
            if let Some(alt) = &device.alternate_id {
                topologies.insert(alt.clone(), topo);
            }
        }
    }
    global_topology_cache().replace_all(topologies);
    // No camera found is no warning (see `media_foundation_camera_list`):
    // Sources would say it couldn't check every device.
    NativeCameraDevices {
        devices,
        warnings: Vec::new(),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn list_native_cameras() -> NativeCameraDevices {
    NativeCameraDevices {
        devices: Vec::new(),
        warnings: vec![
            "Native camera discovery is only available on macOS, Windows and Linux.".to_string(),
        ],
    }
}

pub fn native_camera_name_for_id(camera_id: &str) -> Option<String> {
    let unique_id = parse_native_camera_id(camera_id)?;

    #[cfg(target_os = "macos")]
    {
        macos::camera_name_for_unique_id(&unique_id)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = unique_id;
        None
    }
}

pub fn camera_capability_matrix_for_id(
    camera_id: &str,
) -> Result<Vec<CameraFormatSummary>, String> {
    if parse_windows_dshow_camera_id(camera_id).is_some() {
        return Err(
            "Windows camera capability diagnostics need on-box dshow format probing.".to_string(),
        );
    }

    // Plan 257 S2: every mode the V4L2 node lists, one row per size.
    if let Some(device_path) = crate::linux_v4l2_camera::parse_linux_v4l2_camera_id(camera_id) {
        #[cfg(target_os = "linux")]
        {
            return linux_v4l2_capability_matrix(&device_path);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = device_path;
            return Err("Linux V4L2 camera capability diagnostics need a Linux box.".to_string());
        }
    }

    let unique_id = parse_native_camera_id(camera_id)
        .ok_or_else(|| "Selected camera is not a native AVFoundation camera.".to_string())?;

    #[cfg(target_os = "macos")]
    {
        macos::camera_capability_matrix_for_unique_id(&unique_id)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = unique_id;
        Err(
            "Native AVFoundation camera capability diagnostics are only available on macOS."
                .to_string(),
        )
    }
}

#[cfg(target_os = "linux")]
fn linux_v4l2_capability_matrix(device_path: &str) -> Result<Vec<CameraFormatSummary>, String> {
    let modes = crate::linux_v4l2_camera::cached_v4l2_modes(device_path)?;
    Ok(crate::linux_v4l2_camera::v4l2_size_summary(&modes)
        .into_iter()
        .map(|size| CameraFormatSummary {
            width: size.width,
            height: size.height,
            min_fps: size.min_fps,
            max_fps: size.max_fps,
        })
        .collect())
}

#[cfg(any(target_os = "macos", test))]
pub fn native_camera_device_id(unique_id: &str) -> String {
    format!("{NATIVE_CAMERA_PREFIX}{}", encode_hex(unique_id.as_bytes()))
}

pub fn parse_native_camera_id(id: &str) -> Option<String> {
    let encoded = id.strip_prefix(NATIVE_CAMERA_PREFIX)?;
    let bytes = decode_hex(encoded)?;
    String::from_utf8(bytes).ok()
}

/// Length in lowercase hex characters of the Windows PnP device instance
/// hash appended to twin camera ids (`~<hash>`).
pub const WINDOWS_DSHOW_INSTANCE_HASH_HEX_LEN: usize = 16;

/// Parsed identity of a `camera:windows-dshow:` id (plan 279 M1).
///
/// A camera with a unique friendly name keeps the legacy hex-of-name id
/// (`instance_hash == None`), so saved scenes keep working. When two or more
/// cameras share a friendly name, each gets an id with a short SHA-256 hash
/// of its normalized PnP device instance path (`instance_hash == Some(...)`),
/// which both the Media Foundation symbolic link and DirectShow's
/// `@device_pnp_...` moniker contain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsDshowCameraIdentity {
    pub friendly_name: String,
    pub instance_hash: Option<String>,
}

/// Plain user-facing refusal when a saved Windows camera cannot be matched
/// unambiguously to its USB port (plan 279 M1).
#[cfg(any(test, target_os = "windows"))]
pub(crate) const WINDOWS_TWIN_REPLUG_HINT: &str = "plug it back into the port it used";

/// Extracts the normalized (lowercased) PnP device instance path shared by a
/// Windows Media Foundation symbolic link
/// (`\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-...}\GLOBAL`)
/// and a DirectShow PnP moniker
/// (`@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{65e8773d-...}\global`).
/// Returns `None` for friendly names and software proxy monikers (`@device_sw_...`).
#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_pnp_device_instance_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    // Safe UTF-8 prefix check: non-English camera names (e.g. "USB 视频设备")
    // can split mid-character at byte 12, so never slice with `trimmed[..12]`.
    let without_pnp = trimmed
        .get(..12)
        .filter(|prefix| prefix.eq_ignore_ascii_case("@device_pnp_"))
        .map_or(trimmed, |_| &trimmed[12..]);
    let without_prefix = without_pnp
        .strip_prefix(r"\\?\")
        .or_else(|| without_pnp.strip_prefix(r"\??\"))?;
    // The interface class GUID is the last `#{` segment; a software device's
    // instance can hold braces of its own.
    let (instance, _class) = without_prefix.rsplit_once("#{")?;
    (!instance.is_empty() && instance.contains('#')).then(|| instance.to_ascii_lowercase())
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_pnp_instance_hash(instance_path: &str) -> String {
    use sha2::{Digest, Sha256};

    let normalized = instance_path.to_ascii_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    encode_hex(&digest[..WINDOWS_DSHOW_INSTANCE_HASH_HEX_LEN / 2])
}

pub fn parse_windows_dshow_camera_identity(id: &str) -> Option<WindowsDshowCameraIdentity> {
    let encoded = id.strip_prefix(WINDOWS_DSHOW_CAMERA_PREFIX)?;
    let (name_hex, instance_hash) = match encoded.split_once('~') {
        Some((name_hex, hash)) => {
            if hash.len() != WINDOWS_DSHOW_INSTANCE_HASH_HEX_LEN
                || !hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return None;
            }
            (name_hex, Some(hash.to_string()))
        }
        None => (encoded, None),
    };
    if name_hex.is_empty() {
        return None;
    }
    let bytes = decode_hex(name_hex)?;
    let friendly_name = String::from_utf8(bytes).ok()?;
    Some(WindowsDshowCameraIdentity {
        friendly_name,
        instance_hash,
    })
}

pub fn parse_windows_dshow_camera_id(id: &str) -> Option<String> {
    parse_windows_dshow_camera_identity(id).map(|identity| identity.friendly_name)
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_dshow_camera_device_id(device_name: &str) -> String {
    format!(
        "{WINDOWS_DSHOW_CAMERA_PREFIX}{}",
        encode_hex(device_name.as_bytes())
    )
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_dshow_twin_camera_device_id(
    device_name: &str,
    instance_path: &str,
) -> String {
    format!(
        "{WINDOWS_DSHOW_CAMERA_PREFIX}{}~{}",
        encode_hex(device_name.as_bytes()),
        windows_pnp_instance_hash(instance_path)
    )
}

#[cfg(any(target_os = "macos", test))]
pub fn camera_permission_status(permission: NativeCameraPermission) -> DeviceStatus {
    match permission {
        NativeCameraPermission::Authorized => DeviceStatus::Available,
        NativeCameraPermission::NotDetermined
        | NativeCameraPermission::Denied
        | NativeCameraPermission::Restricted => DeviceStatus::PermissionRequired,
        NativeCameraPermission::Unknown => DeviceStatus::Unavailable,
    }
}

/// The pick with no step-down ceiling (the device list's shortfall note; the
/// camera start goes through `choose_camera_format_under_ceiling`).
#[cfg(any(target_os = "macos", test))]
pub fn choose_camera_format(
    formats: &[CameraFormatSummary],
    target_width: u32,
    target_height: u32,
    target_fps: u32,
) -> Option<CameraFormatChoice> {
    choose_camera_format_with(formats, target_width, target_height, target_fps, None)
}

/// The macOS pick for a capture box, under an armed step-down ceiling when
/// there is one: the box is clamped to the ceiling, oriented like the box
/// (`apply_camera_step_down_ceiling`), and a mode above the ceiling's long
/// side never comes back while one within it exists. The limit is the
/// ceiling's long side, not the box's: a 1280x720 canvas under a 1920x1080
/// ceiling can still take 1080p. Returns the pick and the box it was made
/// for.
#[cfg(any(target_os = "macos", test))]
pub fn choose_camera_format_under_ceiling(
    formats: &[CameraFormatSummary],
    target: (u32, u32),
    target_fps: u32,
    ceiling: Option<(u32, u32)>,
) -> Option<(CameraFormatChoice, (u32, u32))> {
    let target = match ceiling {
        Some(ceiling) => apply_camera_step_down_ceiling(target, ceiling),
        None => target,
    };
    let ceiling_long = ceiling.map(|(width, height)| width.max(height));
    let choice = choose_camera_format_with(formats, target.0, target.1, target_fps, ceiling_long)?;
    Some((choice, target))
}

#[cfg(any(target_os = "macos", test))]
fn choose_camera_format_with(
    formats: &[CameraFormatSummary],
    target_width: u32,
    target_height: u32,
    target_fps: u32,
    ceiling_long: Option<u32>,
) -> Option<CameraFormatChoice> {
    let target_fps = f64::from(target_fps);
    let supports_target = |format: &&CameraFormatSummary| {
        format.width == target_width
            && format.height == target_height
            && format_supports_fps(format, target_fps)
    };

    if let Some(format) = formats.iter().find(supports_target) {
        return Some(CameraFormatChoice {
            format: (*format).clone(),
            fallback_reason: None,
        });
    }

    let canvas = (target_width, target_height);
    let canvas_pixels = u64::from(target_width) * u64::from(target_height);
    let fps_capable = formats
        .iter()
        .filter(|format| format_supports_fps(format, target_fps))
        .collect::<Vec<_>>();
    let mut candidates = if fps_capable.is_empty() {
        formats.iter().collect::<Vec<_>>()
    } else {
        fps_capable
    };
    // An armed step-down: nothing above the ceiling's long side while
    // something within it is left.
    if let Some(limit) = ceiling_long {
        let within = |format: &&CameraFormatSummary| format.width.max(format.height) <= limit;
        if candidates.iter().any(within) {
            candidates.retain(within);
        }
    }
    // A mode within the canvas's long side that reaches it beats any bigger
    // mode (`camera_oversized_modes_give_way`).
    if camera_oversized_modes_give_way(
        canvas,
        candidates
            .iter()
            .map(|format| (format.width, format.height)),
    ) {
        candidates.retain(|format| !camera_mode_is_oversized(canvas, format.width, format.height));
    }
    // The rule every platform shares, among the fps-capable formats (all of
    // them when none reaches the rate): the most
    // canvas-shaped picture once the mode is captured
    // (`camera_mode_usable_pixels`). For a 2560x1440 canvas a square
    // 1552x1552 mode only yields 1552x873 of 16:9 picture, while the native
    // 1920x1080 mode yields all of it; on a 1080x1920 canvas a 4:3 1920x1440
    // mode yields 810x1440 against 1920x1080's 608x1080. A mode bigger than
    // the canvas's long side is captured at that long side, so it is worth
    // no more than one that just reaches it.
    //
    // Ties: when the canvas is covered, the fewest pixels, so a 4K ask does
    // not grab an 8K sensor mode and a 1080p canvas keeps 1920x1440 over 4K.
    // When it is not, the larger capture (more of the camera's field at the
    // same canvas picture: a Continuity Camera's 1920x1440 over 1920x1080 on
    // 1440p), then the fewest pixels.
    let rank = |format: &&CameraFormatSummary| {
        let usable = camera_mode_usable_pixels(canvas, format.width, format.height);
        let capture_pixels = if usable >= canvas_pixels {
            0
        } else {
            let (width, height) = camera_capture_box(canvas, format.width, format.height);
            u64::from(width) * u64::from(height)
        };
        (
            usable,
            capture_pixels,
            std::cmp::Reverse(camera_format_pixels(format)),
            format.max_fps.round().max(0.0) as u64,
        )
    };
    let selected = candidates.into_iter().max_by_key(rank)?;

    Some(CameraFormatChoice {
        format: selected.clone(),
        fallback_reason: Some(format!(
            "Requested {target_width}x{target_height}@{target_fps:.0} was not available; selected native {}x{} at {:.0}-{:.0} fps.",
            selected.width, selected.height, selected.min_fps, selected.max_fps
        )),
    })
}

#[cfg(any(target_os = "macos", test))]
pub fn normalize_camera_formats(mut formats: Vec<CameraFormatSummary>) -> Vec<CameraFormatSummary> {
    formats.retain(|format| {
        format.width > 0
            && format.height > 0
            && format.min_fps.is_finite()
            && format.max_fps.is_finite()
            && format.max_fps > 0.0
            && format.min_fps <= format.max_fps
    });
    formats.sort_by(|left, right| {
        left.width
            .cmp(&right.width)
            .then(left.height.cmp(&right.height))
            .then(left.min_fps.total_cmp(&right.min_fps))
            .then(left.max_fps.total_cmp(&right.max_fps))
    });
    formats.dedup_by(|left, right| {
        left.width == right.width
            && left.height == right.height
            && left.min_fps == right.min_fps
            && left.max_fps == right.max_fps
    });
    formats
}

/// Capture devices advertise the fractional NTSC rates (29.97, 59.94) that
/// broadcast video actually uses, while sessions are configured in whole
/// numbers. Without a tolerance an Elgato Cam Link 4K — whose 2160p format
/// tops out at 29.97 — fails a 30 fps request by 0.03, is dropped from the
/// fps-capable set, and loses to 1080p60: the camera then captures 1080p and
/// the 4K session upscales it, with only a "closest format" warning to show
/// for it. One frame of slack costs nothing and matches the renderer's own
/// FPS_TOLERANCE in camera-format-shortfall.ts.
#[cfg(any(target_os = "macos", test))]
const FPS_TOLERANCE: f64 = 1.0;

#[cfg(any(target_os = "macos", test))]
fn format_supports_fps(format: &CameraFormatSummary, target_fps: f64) -> bool {
    format.min_fps <= target_fps + FPS_TOLERANCE && format.max_fps >= target_fps - FPS_TOLERANCE
}

/// Which part of an advertised frame-rate range a resolved request landed on.
///
/// AVFoundation validates a requested frame duration against the range's own
/// CMTime rationals EXACTLY — for a fixed fractional range (29.97..29.97,
/// 30.00003..30.00003) no decimal approximation of the endpoint survives the
/// comparison. The caller must therefore request the range's own
/// `minFrameDuration`/`maxFrameDuration` CMTime verbatim when the request
/// resolves to an endpoint, and may only build its own rational for a value
/// strictly inside an open range.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub enum CameraFrameRateEndpoint {
    /// Use the range's `minFrameDuration` (the CMTime for its MAX fps).
    RangeMax,
    /// Use the range's `maxFrameDuration` (the CMTime for its MIN fps).
    RangeMin,
    /// Strictly inside the range: a self-built rational duration is safe.
    Interior,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub struct CameraFrameRateResolution {
    /// Index into the ranges slice the request resolved against.
    pub range_index: usize,
    /// The fps the device will actually be asked for.
    pub effective_fps: f64,
    pub endpoint: CameraFrameRateEndpoint,
}

/// Resolves a requested integer fps against a format's advertised
/// `(min_fps, max_fps)` ranges: picks the closest range, clamps into it, and
/// names which endpoint (if any) the clamp landed on.
///
/// The old integer clamp — `requested.min(max.floor()).max(min.ceil())` —
/// inverts on fractional fixed ranges: `30.00003..=30.00003` gives
/// `floor(max) = 30 < ceil(min) = 31`, the empty interval lets `.max(31)`
/// win, and the device rejects `1/31` with an NSException on every camera
/// start (the field-logged 31-on-30 and 61-on-60 requests).
#[cfg(any(target_os = "macos", test))]
pub fn resolve_camera_frame_rate(
    requested_fps: u32,
    ranges: &[(f64, f64)],
) -> Option<CameraFrameRateResolution> {
    let requested = f64::from(requested_fps.clamp(1, 240));
    let mut best: Option<(usize, f64, f64, f64)> = None;
    for (index, &(raw_min, raw_max)) in ranges.iter().enumerate() {
        let min = raw_min.max(0.001);
        let max = raw_max.max(min);
        let clamped = requested.clamp(min, max);
        let distance = (clamped - requested).abs();
        let better = match &best {
            None => true,
            Some((_, _, _, best_distance)) => distance < *best_distance,
        };
        if better {
            best = Some((index, min, max, distance));
        }
    }
    let (range_index, min, max, _) = best?;
    let effective_fps = requested.clamp(min, max);
    // Endpoint detection is by identity of the clamp, not float tolerance: the
    // clamp returns exactly `min` or `max` when it saturates.
    let endpoint = if effective_fps >= max {
        CameraFrameRateEndpoint::RangeMax
    } else if effective_fps <= min {
        CameraFrameRateEndpoint::RangeMin
    } else {
        CameraFrameRateEndpoint::Interior
    };
    Some(CameraFrameRateResolution {
        range_index,
        effective_fps,
        endpoint,
    })
}

#[cfg(any(target_os = "macos", test))]
fn camera_format_pixels(format: &CameraFormatSummary) -> u64 {
    u64::from(format.width) * u64::from(format.height)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }

    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| {
            let high = hex_value(chunk[0])?;
            let low = hex_value(chunk[1])?;
            Some((high << 4) | low)
        })
        .collect()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
mod windows_native {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_VERSION, MFCreateAttributes,
        MFEnumDeviceSources, MFSTARTUP_FULL, MFShutdown, MFStartup,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::GUID;

    pub fn list_native_cameras() -> NativeCameraDevices {
        match list_media_foundation_cameras() {
            Ok(devices) => super::media_foundation_camera_list(devices),
            Err(error) => NativeCameraDevices {
                devices: vec![unavailable_camera(
                    "camera:windows-mediafoundation-unavailable",
                    &format!("MediaFoundation camera discovery failed: {error}"),
                )],
                warnings: vec![format!("MediaFoundation camera discovery failed: {error}")],
            },
        }
    }

    fn list_media_foundation_cameras() -> windows::core::Result<Vec<Device>> {
        let _media_foundation = MediaFoundationSession::start()?;
        let mut attributes = None;
        unsafe { MFCreateAttributes(&mut attributes, 1)? };
        let attributes =
            attributes.expect("MFCreateAttributes returned success without attributes");
        unsafe {
            attributes.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )?
        };

        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        unsafe { MFEnumDeviceSources(&attributes, &mut activates, &mut count)? };

        let mut entries = Vec::new();
        for index in 0..count {
            let activate = unsafe { activates.add(index as usize).read() };
            if let Some(activate) = activate {
                let friendly_name = mf_string(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
                    .unwrap_or_else(|| format!("Camera {}", index + 1));
                let symbolic_link = mf_string(
                    &activate,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                );
                entries.push(MediaFoundationCameraEntry {
                    friendly_name,
                    symbolic_link,
                });
            }
        }
        unsafe { CoTaskMemFree(Some(activates.cast())) };

        let mut instance_by_twin_id = std::collections::HashMap::new();
        for entry in &entries {
            if let Some(instance) = entry
                .symbolic_link
                .as_deref()
                .and_then(windows_pnp_device_instance_path)
            {
                let twin_id = windows_dshow_twin_camera_device_id(&entry.friendly_name, &instance);
                instance_by_twin_id.insert(twin_id, instance);
            }
        }

        let devices = {
            let mut sticky = windows_camera_sticky_ids()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            windows_cameras_from_media_foundation_with_state(entries, &mut sticky)
        };
        let mut topologies = std::collections::HashMap::new();
        for device in &devices {
            let instance = instance_by_twin_id.get(&device.id).or_else(|| {
                device
                    .alternate_id
                    .as_deref()
                    .and_then(|alt| instance_by_twin_id.get(alt))
            });
            if let Some(instance) = instance {
                let topo =
                    crate::camera_topology::windows_cfgmgr::read_windows_camera_topology(instance);
                topologies.insert(device.id.clone(), topo.clone());
                if let Some(alt) = &device.alternate_id {
                    topologies.insert(alt.clone(), topo);
                }
            }
        }
        crate::camera_topology::global_topology_cache().replace_all(topologies);
        Ok(devices)
    }

    fn mf_string(activate: &IMFActivate, key: &GUID) -> Option<String> {
        let len = unsafe { activate.GetStringLength(key).ok()? };
        if len == 0 {
            return None;
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let mut written = 0;
        unsafe {
            activate
                .GetString(key, &mut buffer, Some(&mut written))
                .ok()?;
        }
        utf16_z(&buffer[..written as usize])
    }

    struct MediaFoundationSession;

    impl MediaFoundationSession {
        fn start() -> windows::core::Result<Self> {
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
            Ok(Self)
        }
    }

    impl Drop for MediaFoundationSession {
        fn drop(&mut self) {
            let _ = unsafe { MFShutdown() };
        }
    }

    fn unavailable_camera(id: &str, detail: &str) -> Device {
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: id.to_string(),
            name: "Camera".to_string(),
            kind: DeviceKind::Camera,
            status: DeviceStatus::Unavailable,
            detail: Some(detail.to_string()),
            width: None,
            height: None,
        }
    }
}

/// One raw camera reported by Windows Media Foundation `MFEnumDeviceSources`.
#[cfg(any(test, target_os = "windows"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaFoundationCameraEntry {
    pub friendly_name: String,
    pub symbolic_link: Option<String>,
}

/// Why a Windows Media Foundation control lookup (`camera_low_light`,
/// `camera_system_effect`) could not match a camera id unambiguously.
#[cfg(any(test, target_os = "windows"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowsMfMatchError {
    NotConnected(String),
    Ambiguous(String),
}

/// In-run legacy-id ownership context for a Windows friendly name (plan 279 M1):
/// - `owner_hash`: PnP instance hash of the camera that unambiguously owned the
///   legacy hex-of-name id alone earlier in this run.
/// - `known_other_twin_hashes`: PnP instance hashes of OTHER physical cameras
///   with the same friendly name already seen as twins in this run, so they can
///   never steal the legacy id if the owner is unplugged.
#[cfg(any(test, target_os = "windows"))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WindowsLegacyOwnerContext {
    pub owner_hash: Option<String>,
    pub known_other_twin_hashes: Vec<String>,
}

/// In-run identity memory for Windows cameras (plan 279 M1):
/// - Once a physical camera (`instance_path`) was listed under its twin id
///   (`~<hash>`) in this run, it keeps that id even if its twin is unplugged
///   (so active picks, hotplug state, and low-light settings never churn).
/// - When a physical camera was first listed alone under its legacy name id
///   (`camera:windows-dshow:<hex>`), we remember that physical instance owned
///   that legacy id in this run: if a twin plugs in later, only that camera
///   advertises `alternate_id = Some(legacy_id)` and resolves `legacy_id`.
#[cfg(any(test, target_os = "windows"))]
#[derive(Debug, Default)]
pub(crate) struct WindowsCameraStickyIds {
    /// Physical `instance_path` -> sticky twin id once listed as a twin in this run.
    sticky_twin_id: std::collections::HashMap<String, String>,
    /// Friendly name -> physical `instance_path` that unambiguously owned the
    /// legacy hex-of-name id alone earlier in this run.
    legacy_owner_instance: std::collections::HashMap<String, String>,
    /// Current `id <-> alternate_id` aliases from the latest enumeration, so
    /// per-camera settings (`camera_low_light`) follow the physical camera
    /// across twin plug/unplug.
    current_aliases: std::collections::HashMap<String, String>,
}

#[cfg(any(test, target_os = "windows"))]
impl WindowsCameraStickyIds {
    pub(crate) fn legacy_owner_context(&self, friendly_name: &str) -> WindowsLegacyOwnerContext {
        let owner_instance = self.legacy_owner_instance.get(friendly_name);
        let owner_hash = owner_instance.map(|instance| windows_pnp_instance_hash(instance));
        let mut known_other_twin_hashes = Vec::new();
        for (instance, twin_id) in &self.sticky_twin_id {
            if owner_instance.map(String::as_str) == Some(instance.as_str()) {
                continue;
            }
            if parse_windows_dshow_camera_identity(twin_id)
                .is_some_and(|identity| identity.friendly_name == friendly_name)
            {
                known_other_twin_hashes.push(windows_pnp_instance_hash(instance));
            }
        }
        WindowsLegacyOwnerContext {
            owner_hash,
            known_other_twin_hashes,
        }
    }

    pub(crate) fn alternate_id_for(&self, camera_id: &str) -> Option<String> {
        self.current_aliases.get(camera_id).cloned()
    }
}

#[cfg(any(test, target_os = "windows"))]
fn windows_camera_sticky_ids() -> &'static std::sync::Mutex<WindowsCameraStickyIds> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<WindowsCameraStickyIds>> =
        std::sync::OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(WindowsCameraStickyIds::default()))
}

/// Returns the in-run legacy owner and known other twin hashes for
/// `friendly_name` so DirectShow, Media Foundation low-light, and Studio
/// Effects all resolve an already-running legacy id to its physical owner and
/// never substitute a known twin when the owner is unplugged.
#[cfg(target_os = "windows")]
pub(crate) fn windows_in_run_legacy_owner_context(
    friendly_name: &str,
) -> WindowsLegacyOwnerContext {
    windows_camera_sticky_ids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .legacy_owner_context(friendly_name)
}

/// Alternate camera id (`legacy <-> twin` on Windows, `by-id <-> by-path` on
/// Linux) for `camera_id` from the latest enumeration, so per-camera settings
/// (`camera_low_light`) survive twin plug/unplug.
pub(crate) fn camera_alternate_id_for(camera_id: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Some(alias) = crate::linux_v4l2_camera::linux_camera_alternate_id_for(camera_id) {
        return Some(alias);
    }
    #[cfg(any(test, target_os = "windows"))]
    {
        windows_camera_sticky_ids()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .alternate_id_for(camera_id)
    }
    #[cfg(not(any(test, target_os = "windows")))]
    {
        let _ = camera_id;
        None
    }
}

/// Turns raw Media Foundation video capture entries into Videorc `Device` rows
/// (plan 279 M1) without prior run state (for stateless unit tests).
#[cfg(test)]
pub(crate) fn windows_cameras_from_media_foundation(
    entries: Vec<MediaFoundationCameraEntry>,
) -> Vec<Device> {
    let mut state = WindowsCameraStickyIds::default();
    windows_cameras_from_media_foundation_with_state(entries, &mut state)
}

/// Turns raw Media Foundation video capture entries into Videorc `Device` rows
/// (plan 279 M1), updating in-run sticky ids and `alternate_id` aliases:
/// - Filters out Videorc Camera itself (plan 214 A5).
/// - A lone camera keeps today's hex-of-name id on first listing (with
///   `alternate_id = Some(twin_id)` so scenes saved with that twin resolve when
///   it is alone), or keeps its sticky `twin_id` (with `alternate_id = Some(legacy_id)`)
///   if its twin was unplugged during this run.
/// - Cameras sharing a friendly name each get an id keyed by their normalized
///   PnP device instance path (`~<hash>`), shared with DirectShow's
///   `@device_pnp_...` moniker; only a camera that previously owned the legacy
///   id alone in this run carries `alternate_id = Some(legacy_id)`.
/// - When twins cannot be told apart (missing or identical PnP instance path),
///   they are marked unavailable with a plain reason instead of guessing.
#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_cameras_from_media_foundation_with_state(
    entries: Vec<MediaFoundationCameraEntry>,
    state: &mut WindowsCameraStickyIds,
) -> Vec<Device> {
    let entries: Vec<MediaFoundationCameraEntry> = entries
        .into_iter()
        .filter(|entry| {
            !crate::virtual_camera::is_videorc_camera_windows(
                entry.symbolic_link.as_deref(),
                &entry.friendly_name,
            )
        })
        .collect();

    let mut name_counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for entry in &entries {
        *name_counts.entry(entry.friendly_name.as_str()).or_insert(0) += 1;
    }

    let instances: Vec<Option<String>> = entries
        .iter()
        .map(|entry| {
            entry
                .symbolic_link
                .as_deref()
                .and_then(windows_pnp_device_instance_path)
        })
        .collect();

    let mut twin_instance_counts: std::collections::HashMap<(&str, &str), usize> =
        std::collections::HashMap::new();
    for (entry, instance) in entries.iter().zip(instances.iter()) {
        if name_counts
            .get(entry.friendly_name.as_str())
            .copied()
            .unwrap_or(0)
            > 1
            && let Some(instance) = instance.as_deref()
        {
            *twin_instance_counts
                .entry((entry.friendly_name.as_str(), instance))
                .or_insert(0) += 1;
        }
    }

    state.current_aliases.clear();
    let devices: Vec<Device> = entries
        .iter()
        .zip(instances.iter())
        .enumerate()
        .map(|(index, (entry, instance))| {
            let friendly_name = &entry.friendly_name;
            let legacy_id = windows_dshow_camera_device_id(friendly_name);
            let count = name_counts.get(friendly_name.as_str()).copied().unwrap_or(0);
            if count <= 1 {
                let (id, alternate_id) = match instance.as_deref() {
                    Some(inst) => {
                        let twin_id = windows_dshow_twin_camera_device_id(friendly_name, inst);
                        if let Some(sticky) = state.sticky_twin_id.get(inst).cloned() {
                            // Unplugging the other twin keeps this camera's id
                            // stable for the rest of the run. Only advertise
                            // `legacy_id` as an alternate when THIS camera
                            // owned `legacy_id` earlier in this run — never let
                            // twin 2 steal twin 1's saved scenes or low-light
                            // settings when twin 1 unplugs.
                            let owned_legacy = state
                                .legacy_owner_instance
                                .get(friendly_name.as_str())
                                .map(String::as_str)
                                == Some(inst);
                            (sticky, owned_legacy.then_some(legacy_id.clone()))
                        } else {
                            state
                                .legacy_owner_instance
                                .insert(friendly_name.clone(), inst.to_string());
                            (legacy_id.clone(), Some(twin_id))
                        }
                    }
                    None => (legacy_id.clone(), None),
                };
                if let Some(alt) = alternate_id.as_deref() {
                    state.current_aliases.insert(id.clone(), alt.to_string());
                    state.current_aliases.insert(alt.to_string(), id.clone());
                }
                return Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id,
                    builtin: None,
                    only_known_display: None,
                    id,
                    name: friendly_name.clone(),
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Available,
                    detail: Some(windows_media_foundation_camera_detail(
                        friendly_name,
                        entry.symbolic_link.as_deref().unwrap_or(friendly_name),
                    )),
                    width: None,
                    height: None,
                };
            }

            let unique_instance = instance.as_deref().filter(|inst| {
                twin_instance_counts
                    .get(&(friendly_name.as_str(), *inst))
                    .copied()
                    .unwrap_or(0)
                    == 1
            });
            match unique_instance {
                Some(inst) => {
                    let twin_id = windows_dshow_twin_camera_device_id(friendly_name, inst);
                    state
                        .sticky_twin_id
                        .insert(inst.to_string(), twin_id.clone());
                    // Only the camera that previously held the legacy id alone
                    // in this run carries it as an alternate id; a newly added
                    // twin (or two twins present at launch) gets None.
                    let alternate_id = (state
                        .legacy_owner_instance
                        .get(friendly_name.as_str())
                        .map(String::as_str)
                        == Some(inst))
                    .then_some(legacy_id);
                    if let Some(alt) = alternate_id.as_deref() {
                        state
                            .current_aliases
                            .insert(twin_id.clone(), alt.to_string());
                        state
                            .current_aliases
                            .insert(alt.to_string(), twin_id.clone());
                    }
                    Device {
                        app: None,
                        window_title: None,
                        display_uuid: None,
                        alternate_id,
                        builtin: None,
                        only_known_display: None,
                        id: twin_id,
                        name: friendly_name.clone(),
                        kind: DeviceKind::Camera,
                        status: DeviceStatus::Available,
                        detail: Some(windows_media_foundation_camera_detail(
                            friendly_name,
                            entry.symbolic_link.as_deref().unwrap_or(friendly_name),
                        )),
                        width: None,
                        height: None,
                    }
                }
                None => Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    only_known_display: None,
                    id: format!(
                        "camera:windows-dshow-ambiguous:{}:{}",
                        encode_hex(friendly_name.as_bytes()),
                        index + 1
                    ),
                    name: friendly_name.clone(),
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Unavailable,
                    detail: Some(format!(
                        "Two `{friendly_name}` cameras could not be told apart by USB port. Plug one into another USB port or reconnect it."
                    )),
                    width: None,
                    height: None,
                },
            }
        })
        .collect();
    devices
}

/// Finds the unique Media Foundation entry matching `identity` (plan 279 M1).
/// - A twin id matches only by its PnP device instance path hash, never by
///   friendly name alone.
/// - A legacy hex-of-name id matches by friendly name only when unambiguous;
///   when twins share that name it refuses rather than modifying the wrong
///   camera.
#[cfg(test)]
pub(crate) fn select_windows_mf_camera_index(
    identity: &WindowsDshowCameraIdentity,
    candidates: &[MediaFoundationCameraEntry],
) -> Result<usize, WindowsMfMatchError> {
    select_windows_mf_camera_index_with_owner(
        identity,
        candidates,
        &WindowsLegacyOwnerContext::default(),
    )
}

/// Same as [`select_windows_mf_camera_index`], also honoring in-run legacy-id
/// ownership so a running camera keeps resolving while a twin is plugged in,
/// refuses a known other twin if the owner was unplugged, and still allows an
/// unknown instance (e.g. the same camera moved to another USB port).
#[cfg(any(test, target_os = "windows"))]
pub(crate) fn select_windows_mf_camera_index_with_owner(
    identity: &WindowsDshowCameraIdentity,
    candidates: &[MediaFoundationCameraEntry],
    owner_ctx: &WindowsLegacyOwnerContext,
) -> Result<usize, WindowsMfMatchError> {
    let eligible = candidates.iter().enumerate().filter(|(_, entry)| {
        !crate::virtual_camera::is_videorc_camera_windows(
            entry.symbolic_link.as_deref(),
            &entry.friendly_name,
        )
    });

    if let Some(wanted_hash) = identity.instance_hash.as_deref() {
        let matches: Vec<usize> = eligible
            .filter(|(_, entry)| {
                entry
                    .symbolic_link
                    .as_deref()
                    .and_then(windows_pnp_device_instance_path)
                    .map(|inst| windows_pnp_instance_hash(&inst))
                    .as_deref()
                    == Some(wanted_hash)
            })
            .map(|(index, _)| index)
            .collect();
        return match matches.as_slice() {
            [index] => Ok(*index),
            [] => Err(WindowsMfMatchError::NotConnected(format!(
                "`{}` isn't connected on its saved USB port. {}, or choose it again.",
                identity.friendly_name,
                capitalize_sentence(WINDOWS_TWIN_REPLUG_HINT)
            ))),
            _ => Err(WindowsMfMatchError::Ambiguous(format!(
                "More than one `{}` matched the same USB port, so Videorc could not tell them apart. {}, or choose it again.",
                identity.friendly_name,
                capitalize_sentence(WINDOWS_TWIN_REPLUG_HINT)
            ))),
        };
    }

    // Legacy id with a known in-run owner: check the owner FIRST so unplugging
    // the owner while its twin remains never silently opens the twin.
    if let Some(owner_hash) = owner_ctx.owner_hash.as_deref() {
        let owner_identity = WindowsDshowCameraIdentity {
            friendly_name: identity.friendly_name.clone(),
            instance_hash: Some(owner_hash.to_string()),
        };
        if let Ok(index) = select_windows_mf_camera_index_with_owner(
            &owner_identity,
            candidates,
            &WindowsLegacyOwnerContext::default(),
        ) {
            return Ok(index);
        }
    }

    let matches: Vec<(usize, &MediaFoundationCameraEntry)> = eligible
        .filter(|(_, entry)| entry.friendly_name == identity.friendly_name)
        .collect();
    match matches.as_slice() {
        [(index, entry)] => {
            if owner_ctx.owner_hash.is_some()
                && let Some(entry_hash) = entry
                    .symbolic_link
                    .as_deref()
                    .and_then(windows_pnp_device_instance_path)
                    .map(|inst| windows_pnp_instance_hash(&inst))
                && owner_ctx
                    .known_other_twin_hashes
                    .iter()
                    .any(|known| known == &entry_hash)
            {
                return Err(WindowsMfMatchError::NotConnected(format!(
                    "`{}` isn't connected on its saved USB port. {}, or choose it again.",
                    identity.friendly_name,
                    capitalize_sentence(WINDOWS_TWIN_REPLUG_HINT)
                )));
            }
            Ok(*index)
        }
        [] => Err(WindowsMfMatchError::NotConnected(format!(
            "No camera named `{}` is connected.",
            identity.friendly_name
        ))),
        _ => Err(WindowsMfMatchError::Ambiguous(format!(
            "More than one `{}` is connected, so Videorc can't tell which one this scene used. {}, or choose it again.",
            identity.friendly_name,
            capitalize_sentence(WINDOWS_TWIN_REPLUG_HINT)
        ))),
    }
}

#[cfg(any(test, target_os = "windows"))]
fn capitalize_sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Media Foundation's answer when the search itself worked. Finding no camera
/// (a desktop PC with no webcam, a VM) is not a device problem: the Camera
/// row says so and no warning is raised. Any device-list warning reads as
/// "Videorc couldn't check every device." on Sources, which a camera-less
/// Win11 VM showed beside a green Health (2026-12-17). A failed search keeps
/// its warning.
#[cfg(any(test, target_os = "windows"))]
fn media_foundation_camera_list(found: Vec<Device>) -> NativeCameraDevices {
    if !found.is_empty() {
        return NativeCameraDevices {
            devices: found,
            warnings: Vec::new(),
        };
    }
    NativeCameraDevices {
        devices: vec![Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: "camera:windows-mediafoundation-missing".to_string(),
            name: "Camera".to_string(),
            kind: DeviceKind::Camera,
            status: DeviceStatus::Unavailable,
            detail: Some("MediaFoundation did not report any video capture devices.".to_string()),
            width: None,
            height: None,
        }],
        warnings: Vec::new(),
    }
}

#[cfg(any(test, target_os = "windows"))]
fn windows_media_foundation_camera_detail(friendly_name: &str, capture_name: &str) -> String {
    if capture_name == friendly_name {
        format!("Windows MediaFoundation camera. Recording uses dshow device `{capture_name}`.")
    } else {
        format!(
            "Windows MediaFoundation camera `{friendly_name}`. Recording uses dshow device `{capture_name}`."
        )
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

#[cfg(any(target_os = "macos", test))]
fn camera_default_priority(is_system_preferred: bool, is_builtin: bool) -> u8 {
    if is_system_preferred {
        0
    } else if is_builtin {
        1
    } else {
        2
    }
}

#[cfg(any(target_os = "macos", test))]
fn camera_is_builtin(device_type: &str, is_continuity: bool) -> bool {
    device_type == "AVCaptureDeviceTypeBuiltInWideAngleCamera" && !is_continuity
}

#[cfg(any(target_os = "macos", test))]
fn continuity_camera_label(name: &str) -> String {
    if name.to_ascii_lowercase().contains("iphone") {
        name.to_string()
    } else {
        format!("{name} · iPhone camera")
    }
}

#[cfg(any(target_os = "macos", test))]
fn camera_device_type_label(device_type: &str) -> &str {
    match device_type {
        "AVCaptureDeviceTypeContinuityCamera" => "iPhone camera",
        "AVCaptureDeviceTypeBuiltInWideAngleCamera" => "Built-in camera",
        "AVCaptureDeviceTypeExternal" | "AVCaptureDeviceTypeExternalUnknown" => "External camera",
        _ => "Camera",
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(crate) struct MacAvFoundationCameraEntry {
    pub unique_id: String,
    pub localized_name: String,
    pub device_type: String,
    pub is_continuity: bool,
    pub is_system_preferred: bool,
    pub transport_type: i32,
    pub active_format_detail: Option<String>,
    pub formats: Vec<CameraFormatSummary>,
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn macos_camera_permission_detail(permission: NativeCameraPermission) -> Option<&'static str> {
    match permission {
        NativeCameraPermission::Authorized => None,
        NativeCameraPermission::NotDetermined => {
            Some("Camera permission has not been granted yet.")
        }
        NativeCameraPermission::Denied => Some("Camera permission is denied."),
        NativeCameraPermission::Restricted => Some("Camera permission is restricted by macOS."),
        NativeCameraPermission::Unknown => Some("Camera permission state is unknown."),
    }
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn macos_camera_permission_warning(permission: NativeCameraPermission) -> Option<String> {
    match permission {
        NativeCameraPermission::Authorized => None,
        NativeCameraPermission::NotDetermined => Some(
            "Camera permission has not been granted yet. Open Camera privacy settings if preview shows black frames."
                .to_string(),
        ),
        NativeCameraPermission::Denied | NativeCameraPermission::Restricted => Some(
            "Camera permission is blocked. Open macOS Camera privacy settings and enable Videorc or the development shell."
                .to_string(),
        ),
        NativeCameraPermission::Unknown => {
            Some("Could not determine Camera permission state.".to_string())
        }
    }
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn macos_unavailable_camera(id: &str, detail: &str) -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
        id: id.to_string(),
        name: "Camera".to_string(),
        kind: DeviceKind::Camera,
        status: DeviceStatus::Unavailable,
        detail: Some(detail.to_string()),
        width: None,
        height: None,
    }
}

/// Pure builder for macOS AVFoundation camera rows so twin `uniqueID` handling
/// is tested on every platform (plan 279 M1).
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(crate) fn macos_cameras_from_avfoundation(
    entries: Vec<MacAvFoundationCameraEntry>,
    permission: NativeCameraPermission,
) -> NativeCameraDevices {
    let status = camera_permission_status(permission);
    let mut priorities = std::collections::HashMap::new();
    let mut camera_devices = Vec::new();

    for entry in entries {
        // Plan 214 A5: never list Videorc Camera as a source of itself.
        if crate::virtual_camera::is_videorc_camera_macos(&entry.unique_id, &entry.localized_name) {
            continue;
        }
        let device_id = native_camera_device_id(&entry.unique_id);
        let is_builtin = camera_is_builtin(&entry.device_type, entry.is_continuity);
        priorities.insert(
            device_id.clone(),
            camera_default_priority(entry.is_system_preferred, is_builtin),
        );
        let name = if entry.is_continuity {
            continuity_camera_label(&entry.localized_name)
        } else {
            entry.localized_name
        };
        let type_detail = format!(
            "{} · device type: {} · transport: 0x{:08x}.",
            if entry.is_continuity {
                "iPhone camera"
            } else {
                camera_device_type_label(&entry.device_type)
            },
            entry.device_type,
            entry.transport_type
        );
        let formats = normalize_camera_formats(entry.formats);
        let permission_detail = macos_camera_permission_detail(permission);
        let detail = match (entry.active_format_detail, permission_detail) {
            (Some(active_format), Some(permission_detail)) => {
                format!("{permission_detail} {active_format}")
            }
            (Some(active_format), None) => active_format,
            (None, Some(permission_detail)) => permission_detail.to_string(),
            (None, None) => {
                "Native AVFoundation camera. Recording currently uses the FFmpeg fallback bridge."
                    .to_string()
            }
        };

        let choice = choose_camera_format(&formats, 1920, 1080, 30);
        let detail = if let Some(reason) = choice.and_then(|choice| choice.fallback_reason) {
            format!("{detail} {reason}")
        } else {
            detail
        };

        camera_devices.push(Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            // Plan 263 R3: the ring light's default screen reads it.
            builtin: Some(is_builtin),
            only_known_display: None,
            id: device_id,
            name,
            kind: DeviceKind::Camera,
            status: status.clone(),
            detail: Some(format!("{type_detail} {detail}")),
            width: None,
            height: None,
        });
    }

    // Discovery order is the default order consumed by Studio and first run.
    // A saved selection is resolved before this default in the renderer.
    camera_devices.sort_by_key(|camera| priorities.get(&camera.id).copied().unwrap_or(2));
    if camera_devices.is_empty() {
        camera_devices.push(macos_unavailable_camera(
            "camera:avfoundation-native-missing",
            if status == DeviceStatus::PermissionRequired {
                "AVFoundation did not return cameras. Camera permission may be missing."
            } else {
                "AVFoundation did not return any video cameras."
            },
        ));
    }

    NativeCameraDevices {
        devices: camera_devices,
        warnings: macos_camera_permission_warning(permission)
            .into_iter()
            .collect(),
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    #[allow(deprecated)]
    use objc2_av_foundation::AVCaptureDeviceTypeExternalUnknown;
    use objc2_av_foundation::{
        AVAuthorizationStatus, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
        AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera, AVMediaTypeMuxed,
        AVMediaTypeVideo,
    };
    use objc2_core_media::CMVideoFormatDescriptionGetDimensions;
    use objc2_foundation::{NSArray, NSString};

    pub(crate) fn avfoundation_video_device_uids() -> Option<Vec<String>> {
        let video_type = unsafe { AVMediaTypeVideo }?;
        let muxed_type = unsafe { AVMediaTypeMuxed }?;
        let mut uids = Vec::new();
        for media_type in [video_type, muxed_type] {
            #[allow(deprecated)]
            let devices = unsafe { AVCaptureDevice::devicesWithMediaType(media_type) };
            for index in 0..devices.count() {
                let device = devices.objectAtIndex(index);
                uids.push(unsafe { device.uniqueID() }.to_string());
            }
        }
        Some(uids)
    }

    pub fn list_native_cameras() -> NativeCameraDevices {
        let Some(video_media_type) = video_media_type() else {
            return NativeCameraDevices {
                devices: vec![macos_unavailable_camera(
                    "camera:avfoundation-native-media-type-missing",
                    "AVFoundation video media type is unavailable.",
                )],
                warnings: vec!["AVFoundation video media type is unavailable.".to_string()],
            };
        };

        let permission = native_camera_permission();
        // External and Continuity are distinct opt-in types starting with Sonoma.
        let external = NSString::from_str("AVCaptureDeviceTypeExternal");
        let continuity = NSString::from_str("AVCaptureDeviceTypeContinuityCamera");
        let mut types = vec![unsafe { AVCaptureDeviceTypeBuiltInWideAngleCamera }];
        if objc2::available!(macos = 14.0) {
            types.extend([&*external, &*continuity]);
        } else {
            #[allow(deprecated)]
            types.push(unsafe { AVCaptureDeviceTypeExternalUnknown });
        }
        let discovery = unsafe {
            AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
                &NSArray::from_slice(&types),
                Some(video_media_type),
                AVCaptureDevicePosition::Unspecified,
            )
        };
        let devices = unsafe { discovery.devices() };
        let preferred_id = if objc2::available!(macos = 14.0) {
            unsafe { AVCaptureDevice::systemPreferredCamera() }
                .map(|camera| unsafe { camera.uniqueID() }.to_string())
        } else {
            None
        };
        let mut entries = Vec::with_capacity(devices.count());

        for index in 0..devices.count() {
            let camera = devices.objectAtIndex(index);
            let unique_id = unsafe { camera.uniqueID() };
            let unique_id =
                ns_string_to_string(&unique_id).unwrap_or_else(|| format!("unknown-{index}"));
            let localized_name = unsafe { camera.localizedName() };
            let localized_name = ns_string_to_string(&localized_name)
                .unwrap_or_else(|| format!("Camera {}", index + 1));
            let device_type = unsafe { camera.deviceType() }.to_string();
            let is_continuity = device_type == "AVCaptureDeviceTypeContinuityCamera"
                || (objc2::available!(macos = 13.0) && unsafe { camera.isContinuityCamera() });
            entries.push(MacAvFoundationCameraEntry {
                is_system_preferred: preferred_id.as_deref() == Some(unique_id.as_str()),
                unique_id,
                localized_name,
                device_type,
                is_continuity,
                transport_type: unsafe { camera.transportType() },
                active_format_detail: active_camera_format_detail(&camera),
                formats: camera_formats(&camera),
            });
        }

        let io_devices = crate::camera_topology::macos_iokit::list_usb_host_devices();
        let mut topologies = std::collections::HashMap::new();
        for entry in &entries {
            let is_builtin = entry.device_type == "AVCaptureDeviceTypeBuiltInWideAngleCamera";
            let topo = crate::camera_topology::resolve_macos_camera_topology(
                &entry.unique_id,
                is_builtin,
                entry.is_continuity,
                &io_devices,
            );
            topologies.insert(format_native_camera_id(&entry.unique_id), topo);
        }
        crate::camera_topology::global_topology_cache().replace_all(topologies);

        macos_cameras_from_avfoundation(entries, permission)
    }

    pub fn camera_name_for_unique_id(unique_id: &str) -> Option<String> {
        // Plan 214 A5: a saved id naming Videorc Camera resolves to nothing.
        if crate::virtual_camera::is_videorc_camera_macos(unique_id, "") {
            return None;
        }
        let unique_id = NSString::from_str(unique_id);
        let camera = unsafe { AVCaptureDevice::deviceWithUniqueID(&unique_id) }?;
        let name = unsafe { camera.localizedName() };
        ns_string_to_string(&name)
    }

    pub fn camera_capability_matrix_for_unique_id(
        unique_id: &str,
    ) -> Result<Vec<CameraFormatSummary>, String> {
        let unique_id = NSString::from_str(unique_id);
        let camera = unsafe { AVCaptureDevice::deviceWithUniqueID(&unique_id) }
            .ok_or_else(|| "Camera device is missing.".to_string())?;
        let formats = normalize_camera_formats(camera_formats(&camera));
        if formats.is_empty() {
            Err("Camera did not report usable AVFoundation video formats.".to_string())
        } else {
            Ok(formats)
        }
    }

    fn native_camera_permission() -> NativeCameraPermission {
        let Some(video_media_type) = video_media_type() else {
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

    fn video_media_type() -> Option<&'static objc2_av_foundation::AVMediaType> {
        unsafe { AVMediaTypeVideo }
    }

    fn camera_formats(camera: &AVCaptureDevice) -> Vec<CameraFormatSummary> {
        let formats = unsafe { camera.formats() };
        let mut summaries = Vec::new();

        for index in 0..formats.count() {
            let format = formats.objectAtIndex(index);
            let description = unsafe { format.formatDescription() };
            let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
            let ranges = unsafe { format.videoSupportedFrameRateRanges() };

            for range_index in 0..ranges.count() {
                let range = ranges.objectAtIndex(range_index);
                summaries.push(CameraFormatSummary {
                    width: dimensions.width.max(0) as u32,
                    height: dimensions.height.max(0) as u32,
                    min_fps: unsafe { range.minFrameRate() },
                    max_fps: unsafe { range.maxFrameRate() },
                });
            }
        }

        summaries
    }

    fn active_camera_format_detail(camera: &AVCaptureDevice) -> Option<String> {
        let active_format = unsafe { camera.activeFormat() };
        let description = unsafe { active_format.formatDescription() };
        let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
        let ranges = unsafe { active_format.videoSupportedFrameRateRanges() };
        let max_fps = max_frame_rate(&ranges);
        let width = dimensions.width.max(0);
        let height = dimensions.height.max(0);

        if width == 0 || height == 0 {
            return None;
        }

        Some(match max_fps {
            Some(max_fps) => format!(
                "Native AVFoundation camera active format: {width}x{height} up to {max_fps:.0} fps. Recording currently uses the FFmpeg fallback bridge."
            ),
            None => format!(
                "Native AVFoundation camera active format: {width}x{height}. Recording currently uses the FFmpeg fallback bridge."
            ),
        })
    }

    fn max_frame_rate(
        ranges: &objc2_foundation::NSArray<objc2_av_foundation::AVFrameRateRange>,
    ) -> Option<f64> {
        let mut max_fps: Option<f64> = None;
        for index in 0..ranges.count() {
            let range = ranges.objectAtIndex(index);
            let fps = unsafe { range.maxFrameRate() };
            max_fps = Some(max_fps.map_or(fps, |current| current.max(fps)));
        }
        max_fps
    }

    fn ns_string_to_string(value: &NSString) -> Option<String> {
        let value = value.to_string();
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_with_no_camera_has_a_camera_row_and_no_warning() {
        let none = media_foundation_camera_list(Vec::new());
        assert!(none.warnings.is_empty(), "{:?}", none.warnings);
        assert_eq!(none.devices.len(), 1);
        assert_eq!(none.devices[0].kind, DeviceKind::Camera);
        assert_eq!(none.devices[0].status, DeviceStatus::Unavailable);

        let mut camera = none.devices[0].clone();
        camera.id = "camera:dshow:USB".to_string();
        camera.status = DeviceStatus::Available;
        let found = media_foundation_camera_list(vec![camera.clone()]);
        assert!(found.warnings.is_empty());
        assert_eq!(found.devices, vec![camera]);
    }

    #[test]
    fn continuity_camera_label_only_adds_the_tag_when_iphone_is_absent() {
        for (name, expected) in [
            ("iPhone Camera", "iPhone Camera"),
            ("Uroš's iPhone Camera", "Uroš's iPhone Camera"),
            ("IPHONE Camera", "IPHONE Camera"),
            ("My iPhOnE", "My iPhOnE"),
            ("Orc phone", "Orc phone · iPhone camera"),
            ("", " · iPhone camera"),
        ] {
            assert_eq!(continuity_camera_label(name), expected, "name: {name:?}");
        }
    }

    #[test]
    fn camera_defaults_prefer_the_system_then_builtin_then_discovery_order() {
        let mut cameras = [
            ("iPhone", false, false),
            ("USB", false, false),
            ("Built-in", false, true),
        ];
        cameras
            .sort_by_key(|(_, preferred, builtin)| camera_default_priority(*preferred, *builtin));
        assert_eq!(cameras[0].0, "Built-in");
        cameras[2].1 = true;
        cameras
            .sort_by_key(|(_, preferred, builtin)| camera_default_priority(*preferred, *builtin));
        assert_eq!(cameras[0].0, "USB");
        assert_eq!(cameras[1].0, "Built-in");
    }

    #[test]
    fn a_ventura_continuity_camera_does_not_get_builtin_default_priority() {
        let legacy_type = "AVCaptureDeviceTypeBuiltInWideAngleCamera";
        assert!(camera_is_builtin(legacy_type, false));
        assert!(!camera_is_builtin(legacy_type, true));
        assert!(
            camera_default_priority(false, camera_is_builtin(legacy_type, false))
                < camera_default_priority(false, camera_is_builtin(legacy_type, true))
        );
    }

    #[test]
    fn camera_device_types_have_plain_labels() {
        assert_eq!(
            camera_device_type_label("AVCaptureDeviceTypeContinuityCamera"),
            "iPhone camera"
        );
        assert_eq!(
            camera_device_type_label("AVCaptureDeviceTypeBuiltInWideAngleCamera"),
            "Built-in camera"
        );
        assert_eq!(
            camera_device_type_label("AVCaptureDeviceTypeExternal"),
            "External camera"
        );
        assert_eq!(camera_device_type_label("future"), "Camera");
    }

    #[test]
    fn native_camera_ids_round_trip_unique_ids() {
        let unique_id = "AppleCamera-0x8020000005ac8514";
        let device_id = native_camera_device_id(unique_id);

        assert_eq!(
            parse_native_camera_id(&device_id).as_deref(),
            Some(unique_id)
        );
        assert_eq!(parse_native_camera_id("camera:avfoundation:0"), None);
        assert_eq!(
            parse_native_camera_id("camera:avfoundation-native:not-hex"),
            None
        );
    }

    #[test]
    fn parses_windows_dshow_camera_ids() {
        assert_eq!(
            parse_windows_dshow_camera_id("camera:windows-dshow:5553422043616d657261").as_deref(),
            Some("USB Camera")
        );
        assert_eq!(
            parse_windows_dshow_camera_id(&windows_dshow_camera_device_id(
                r"@\\?\usb#vid_1234&pid_5678"
            ))
            .as_deref(),
            Some(r"@\\?\usb#vid_1234&pid_5678")
        );
        assert_eq!(
            parse_windows_dshow_camera_id("camera:windows-dshow:not-hex"),
            None
        );
        assert_eq!(parse_windows_dshow_camera_id("camera:avfoundation:0"), None);
    }

    #[test]
    fn windows_dshow_camera_capabilities_report_pending_format_probe() {
        let error = camera_capability_matrix_for_id("camera:windows-dshow:5553422043616d657261")
            .unwrap_err();

        assert_eq!(
            error,
            "Windows camera capability diagnostics need on-box dshow format probing."
        );
    }

    #[test]
    fn describes_windows_mediafoundation_camera_detail() {
        assert_eq!(
            windows_media_foundation_camera_detail("USB Camera", r"@\\?\usb#vid_1234"),
            r"Windows MediaFoundation camera `USB Camera`. Recording uses dshow device `@\\?\usb#vid_1234`."
        );
        assert_eq!(
            windows_media_foundation_camera_detail("USB Camera", "USB Camera"),
            "Windows MediaFoundation camera. Recording uses dshow device `USB Camera`."
        );
    }

    #[test]
    fn trims_utf16_null_terminated_camera_names() {
        let mut value = [0u16; 8];
        value[0] = 'C' as u16;
        value[1] = 'a' as u16;
        value[2] = 'm' as u16;

        assert_eq!(utf16_z(&value).as_deref(), Some("Cam"));
        assert_eq!(utf16_z(&[0, 0, 0]), None);
    }

    #[test]
    fn maps_camera_permission_to_device_status() {
        assert_eq!(
            camera_permission_status(NativeCameraPermission::Authorized),
            DeviceStatus::Available
        );
        for permission in [
            NativeCameraPermission::NotDetermined,
            NativeCameraPermission::Denied,
            NativeCameraPermission::Restricted,
        ] {
            assert_eq!(
                camera_permission_status(permission),
                DeviceStatus::PermissionRequired
            );
        }
        assert_eq!(
            camera_permission_status(NativeCameraPermission::Unknown),
            DeviceStatus::Unavailable
        );
    }

    #[test]
    fn chooses_exact_camera_format_when_available() {
        let formats = vec![
            CameraFormatSummary {
                width: 1280,
                height: 720,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 1920, 1080, 30).unwrap();

        assert_eq!(choice.format.width, 1920);
        assert_eq!(choice.format.height, 1080);
        assert_eq!(choice.fallback_reason, None);
    }

    #[test]
    fn chooses_clear_camera_format_fallback() {
        let formats = vec![CameraFormatSummary {
            width: 1280,
            height: 720,
            min_fps: 1.0,
            max_fps: 60.0,
        }];

        let choice = choose_camera_format(&formats, 1920, 1080, 30).unwrap();

        assert_eq!(choice.format.width, 1280);
        assert!(choice.fallback_reason.unwrap().contains("not available"));
    }

    #[test]
    fn chooses_smallest_native_format_covering_target_at_requested_fps() {
        let formats = vec![
            CameraFormatSummary {
                width: 640,
                height: 360,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 30.0,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 1280, 720, 30).unwrap();

        assert_eq!(choice.format.width, 1920);
        assert_eq!(choice.format.height, 1080);
    }

    #[test]
    fn chooses_largest_format_at_requested_fps_when_no_mode_covers_target() {
        let formats = vec![
            CameraFormatSummary {
                width: 1280,
                height: 720,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 3840, 2160, 60).unwrap();

        assert_eq!(choice.format.width, 1920);
        assert_eq!(choice.format.height, 1080);
        assert!(
            choice
                .fallback_reason
                .unwrap()
                .contains("selected native 1920x1080")
        );
    }

    #[test]
    fn falls_back_to_largest_mode_when_requested_fps_is_unavailable() {
        let formats = vec![
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 30.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 3840, 2160, 60).unwrap();

        assert_eq!(choice.format.width, 3840);
        assert_eq!(choice.format.height, 2160);
        assert!(choice.fallback_reason.unwrap().contains("1-30 fps"));
    }

    /// The built-in MacBook Pro Camera, as macOS enumerates it (issue #977):
    /// a square mode with more pixels than its native 16:9 one.
    fn macbook_pro_camera_formats() -> Vec<CameraFormatSummary> {
        [
            (640, 480),
            (1280, 720),
            (1760, 1328),
            (1328, 1760),
            (1552, 1552),
            (1920, 1080),
            (1080, 1920),
        ]
        .into_iter()
        .map(|(width, height)| CameraFormatSummary {
            width,
            height,
            min_fps: 15.0,
            max_fps: 30.0,
        })
        .collect()
    }

    #[test]
    fn a_1440p_canvas_takes_the_native_16_9_mode_over_the_larger_square_one() {
        // 1552x1552 has more pixels, but only a 1552x873 slice of it is 16:9.
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 2560, 1440, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        assert!(
            choice
                .fallback_reason
                .unwrap()
                .contains("Requested 2560x1440@30 was not available; selected native 1920x1080")
        );
    }

    #[test]
    fn a_4k_canvas_takes_the_native_16_9_mode_over_the_larger_square_one() {
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 3840, 2160, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
    }

    #[test]
    fn a_vertical_1440p_canvas_takes_the_native_vertical_mode() {
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 1440, 2560, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1080, 1920));
    }

    #[test]
    fn a_large_square_canvas_takes_the_square_mode() {
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 2160, 2160, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1552, 1552));
    }

    #[test]
    fn a_1080p_canvas_still_takes_the_exact_native_mode() {
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 1920, 1080, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        assert_eq!(choice.fallback_reason, None);
    }

    #[test]
    fn a_1440p60_canvas_beyond_the_cameras_rate_still_takes_the_16_9_mode() {
        // No mode reaches 60 fps, so the any-rate fallback ranks the same way.
        let choice = choose_camera_format(&macbook_pro_camera_formats(), 2560, 1440, 60).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        assert!(choice.fallback_reason.is_some());
    }

    #[test]
    fn equal_canvas_shaped_regions_keep_the_larger_format() {
        // iPhone Continuity Camera: both supply a full 1920x1080 16:9 region,
        // so total pixels decide exactly as before.
        let formats = vec![
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 30.0,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1440,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 2560, 1440, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1440));
    }

    /// The owner's Elgato Cam Link 4K, as macOS enumerates it: the 2160p mode
    /// runs at the fractional NTSC rate, the 1080p modes go faster.
    fn cam_link_4k_formats() -> Vec<CameraFormatSummary> {
        vec![
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 29.97,
                max_fps: 29.97,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 59.94,
                max_fps: 59.94,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 29.97,
                max_fps: 29.97,
            },
            CameraFormatSummary {
                width: 1280,
                height: 720,
                min_fps: 59.94,
                max_fps: 59.94,
            },
        ]
    }

    #[test]
    fn captures_4k_natively_when_the_camera_runs_at_the_fractional_ntsc_rate() {
        // 29.97 is not 30, and demanding an exact match made a 4K30 session
        // capture 1080p60 and upscale it — the camera's own 4K mode was
        // discarded for being 0.03 fps short.
        let choice = choose_camera_format(&cam_link_4k_formats(), 3840, 2160, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (3840, 2160));
        assert!(
            choice.fallback_reason.is_none(),
            "a native-resolution capture at the device's own rate is not a fallback: {:?}",
            choice.fallback_reason
        );
    }

    #[test]
    fn still_reports_a_shortfall_when_the_camera_truly_cannot_reach_the_request() {
        // 60 fps at 4K is genuinely beyond this device, so the warning the
        // owner sees in that case is honest and must survive.
        let choice = choose_camera_format(&cam_link_4k_formats(), 3840, 2160, 60).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        assert!(choice.fallback_reason.is_some());
    }

    #[test]
    fn prefers_covering_resolution_over_a_faster_smaller_format() {
        // Both satisfy 30 fps; only one keeps the image native for a 4K canvas.
        let formats = vec![
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 120.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 30.0,
            },
        ];

        let choice = choose_camera_format(&formats, 3840, 2160, 30).unwrap();

        assert_eq!((choice.format.width, choice.format.height), (3840, 2160));
    }

    #[test]
    fn fps_tolerance_does_not_accept_a_format_that_is_a_whole_tier_short() {
        // Tolerance is one frame, not a licence to call 30 fps "close to 60".
        let formats = vec![CameraFormatSummary {
            width: 1920,
            height: 1080,
            min_fps: 1.0,
            max_fps: 30.0,
        }];

        let choice = choose_camera_format(&formats, 1920, 1080, 60).unwrap();

        assert!(choice.fallback_reason.is_some());
    }

    #[test]
    fn normalizes_camera_format_matrix_for_diagnostics() {
        let formats = normalize_camera_formats(vec![
            CameraFormatSummary {
                width: 0,
                height: 2160,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 60.0,
            },
            CameraFormatSummary {
                width: 1920,
                height: 1080,
                min_fps: 1.0,
                max_fps: 30.0,
            },
            CameraFormatSummary {
                width: 3840,
                height: 2160,
                min_fps: 1.0,
                max_fps: 60.0,
            },
        ]);

        assert_eq!(
            formats,
            vec![
                CameraFormatSummary {
                    width: 1920,
                    height: 1080,
                    min_fps: 1.0,
                    max_fps: 30.0,
                },
                CameraFormatSummary {
                    width: 3840,
                    height: 2160,
                    min_fps: 1.0,
                    max_fps: 60.0,
                },
            ]
        );
    }
    #[test]
    fn frame_rate_resolution_lands_on_the_fractional_fixed_range_endpoint() {
        // Field log 2026-08-27: range 30.00003..=30.00003 (1000000/30000030).
        // The old integer clamp produced 31 fps — outside the range — and the
        // device rejected it with an NSException on every camera start.
        let resolved = super::resolve_camera_frame_rate(30, &[(30.000_03, 30.000_03)]).unwrap();
        assert_eq!(resolved.range_index, 0);
        assert_eq!(resolved.endpoint, super::CameraFrameRateEndpoint::RangeMax);
        assert!((resolved.effective_fps - 30.000_03).abs() < 1e-9);
    }

    #[test]
    fn frame_rate_resolution_handles_the_sixty_on_fifty_nine_ninety_four_sibling() {
        let resolved = super::resolve_camera_frame_rate(60, &[(59.94, 59.94)]).unwrap();
        assert_eq!(resolved.endpoint, super::CameraFrameRateEndpoint::RangeMax);
        assert!((resolved.effective_fps - 59.94).abs() < 1e-9);
    }

    #[test]
    fn frame_rate_resolution_picks_the_closest_of_several_ranges() {
        let ranges = [(25.0, 25.0), (30.0, 30.0), (50.0, 50.0)];
        let resolved = super::resolve_camera_frame_rate(30, &ranges).unwrap();
        assert_eq!(resolved.range_index, 1);
        // An interior hit inside a wide range self-builds its duration.
        let wide = super::resolve_camera_frame_rate(30, &[(1.0, 60.0)]).unwrap();
        assert_eq!(wide.endpoint, super::CameraFrameRateEndpoint::Interior);
        assert!((wide.effective_fps - 30.0).abs() < f64::EPSILON);
    }

    #[test]
    fn frame_rate_resolution_clamps_and_survives_degenerate_input() {
        let low = super::resolve_camera_frame_rate(5, &[(24.0, 60.0)]).unwrap();
        assert_eq!(low.endpoint, super::CameraFrameRateEndpoint::RangeMin);
        assert!((low.effective_fps - 24.0).abs() < f64::EPSILON);
        let high = super::resolve_camera_frame_rate(120, &[(1.0, 30.0)]).unwrap();
        assert_eq!(high.endpoint, super::CameraFrameRateEndpoint::RangeMax);
        assert!(super::resolve_camera_frame_rate(30, &[]).is_none());
        // Junk ranges never panic and never resolve below the sane floor.
        let junk = super::resolve_camera_frame_rate(30, &[(-5.0, -1.0)]).unwrap();
        assert!(junk.effective_fps > 0.0);
    }
    #[test]
    fn camera_step_down_arms_once_and_only_above_the_ceiling() {
        let id = "camera:avfoundation-native:test-step-down";
        super::clear_camera_step_down(id);
        // No negotiation recorded yet: nothing to step down from.
        assert!(!super::arm_camera_step_down(id));
        // Already at/below the ceiling: no step-down.
        super::record_negotiated_camera_format(id, 1920, 1080);
        assert!(!super::arm_camera_step_down(id));
        // Above the ceiling: arms exactly once.
        super::record_negotiated_camera_format(id, 3840, 2160);
        assert!(super::arm_camera_step_down(id));
        assert_eq!(
            super::camera_format_ceiling(id),
            Some(super::CAMERA_STEP_DOWN_CEILING)
        );
        assert!(!super::arm_camera_step_down(id), "second arm is a no-op");
        super::clear_camera_step_down(id);
        assert_eq!(super::camera_format_ceiling(id), None);
    }

    fn formats_at_30(sizes: &[(u32, u32)]) -> Vec<CameraFormatSummary> {
        sizes
            .iter()
            .map(|&(width, height)| CameraFormatSummary {
                width,
                height,
                min_fps: 1.0,
                max_fps: 30.0,
            })
            .collect()
    }

    #[test]
    fn the_capture_box_keeps_the_cameras_shape_up_to_the_canvas_long_side() {
        // Portrait camera plan, L1: a landscape camera on a vertical canvas
        // keeps its full size (this was 1080x608).
        assert_eq!(
            super::camera_capture_box((1080, 1920), 1920, 1080),
            (1920, 1080)
        );
        assert_eq!(
            super::camera_capture_box((1080, 1920), 1920, 1440),
            (1920, 1440)
        );
        // A portrait camera on a landscape canvas, likewise (was 608x1080).
        assert_eq!(
            super::camera_capture_box((1920, 1080), 1080, 1920),
            (1080, 1920)
        );
        // Bigger than the canvas's long side: scaled down, shape kept.
        assert_eq!(
            super::camera_capture_box((1080, 1920), 3840, 2160),
            (1920, 1080)
        );
        assert_eq!(
            super::camera_capture_box((1280, 720), 1920, 1440),
            (1280, 960)
        );
        // Never enlarged.
        assert_eq!(
            super::camera_capture_box((1920, 1080), 640, 480),
            (640, 480)
        );
        assert_eq!(super::camera_capture_box((0, 0), 640, 480), (640, 480));
    }

    #[test]
    fn a_vertical_canvas_takes_the_4_3_mode_over_16_9() {
        // Portrait camera plan, L2: 1920x1440 gives 810x1440 of 9:16 picture,
        // 1920x1080 only 608x1080.
        let formats = formats_at_30(&[(1920, 1080), (1920, 1440)]);
        let choice = choose_camera_format(&formats, 1080, 1920, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1920, 1440));
        // A true portrait mode beats both.
        let formats = formats_at_30(&[(1920, 1080), (1920, 1440), (1080, 1920)]);
        let choice = choose_camera_format(&formats, 1080, 1920, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1080, 1920));
    }

    #[test]
    fn a_1080p_class_canvas_does_not_take_4k_over_1920x1440() {
        let formats = formats_at_30(&[(3840, 2160), (1920, 1440)]);
        for (width, height) in [(1080, 1920), (1920, 1080)] {
            let choice = choose_camera_format(&formats, width, height, 30).unwrap();
            assert_eq!(
                (choice.format.width, choice.format.height),
                (1920, 1440),
                "{width}x{height} canvas"
            );
        }
        // On a portrait canvas 4K is captured at 1920x1080, so plain 1080p
        // is as good and lighter.
        let formats = formats_at_30(&[(3840, 2160), (1920, 1080)]);
        let choice = choose_camera_format(&formats, 1080, 1920, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
    }

    #[test]
    fn the_step_down_ceiling_is_oriented_like_the_capture_box() {
        let ceiling = super::CAMERA_STEP_DOWN_CEILING;
        assert_eq!(
            super::apply_camera_step_down_ceiling((2160, 3840), ceiling),
            (1080, 1920)
        );
        assert_eq!(
            super::apply_camera_step_down_ceiling((1080, 1920), ceiling),
            (1080, 1920)
        );
        assert_eq!(
            super::apply_camera_step_down_ceiling((3840, 2160), ceiling),
            (1920, 1080)
        );
        // A portrait 1080x1920 mode is not above the ceiling.
        let id = "camera:avfoundation-native:test-portrait-step-down";
        super::clear_camera_step_down(id);
        super::record_negotiated_camera_format(id, 1080, 1920);
        assert!(!super::arm_camera_step_down(id));
        super::record_negotiated_camera_format(id, 2160, 3840);
        assert!(super::arm_camera_step_down(id));
        super::clear_camera_step_down(id);
    }

    #[test]
    fn the_step_down_never_arms_when_the_ceiling_changes_nothing() {
        // 1920x1440 on a 1080x1920 canvas: under the 1080x1920 ceiling the
        // same mode would be picked again, so arming would only restart it.
        let id = "camera:avfoundation-native:test-no-op-step-down";
        super::clear_camera_step_down(id);
        super::record_negotiated_camera_format(id, 1920, 1440);
        assert!(!super::arm_camera_step_down(id));
        let (choice, target) = super::choose_camera_format_under_ceiling(
            &formats_at_30(&[(1920, 1080), (1920, 1440)]),
            (1080, 1920),
            30,
            Some(super::CAMERA_STEP_DOWN_CEILING),
        )
        .unwrap();
        assert_eq!(target, (1080, 1920));
        assert_eq!((choice.format.width, choice.format.height), (1920, 1440));
        // A 12 MP 4:3 mode has a tier below it.
        super::record_negotiated_camera_format(id, 4032, 3024);
        assert!(super::arm_camera_step_down(id));
        super::clear_camera_step_down(id);
    }

    #[test]
    fn a_vertical_canvas_never_takes_an_oversized_4_3_mode_over_1080p() {
        // Neon on #3071: capped to 1920x1440 these give more 9:16 picture
        // than 1920x1080, but they open a 5-12 MP sensor mode for it.
        for big in [(2592, 1944), (3840, 2880), (4032, 3024)] {
            let formats = formats_at_30(&[(1920, 1080), big]);
            let choice = choose_camera_format(&formats, 1080, 1920, 30).unwrap();
            assert_eq!(
                (choice.format.width, choice.format.height),
                (1920, 1080),
                "{big:?}"
            );
        }
    }

    #[test]
    fn a_vertical_canvas_keeps_1920x1440_over_portrait_4k_and_square_modes() {
        for big in [(2160, 3840), (2160, 2160)] {
            let formats = formats_at_30(&[(1920, 1440), big]);
            let choice = choose_camera_format(&formats, 1080, 1920, 30).unwrap();
            assert_eq!(
                (choice.format.width, choice.format.height),
                (1920, 1440),
                "{big:?}"
            );
        }
    }

    #[test]
    fn a_small_canvas_still_takes_the_smallest_covering_oversized_mode() {
        // Nothing within 1280 reaches it, so the smallest covering mode wins
        // (and 4K is not picked over it).
        let formats = formats_at_30(&[(640, 360), (3840, 2160), (1920, 1080)]);
        let choice = choose_camera_format(&formats, 1280, 720, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        // 720p is all a 1080p canvas has within its long side: the covering
        // 4K mode still wins on macOS, as on main (the step-down guards it).
        let formats = formats_at_30(&[(1280, 720), (3840, 2160)]);
        let choice = choose_camera_format(&formats, 1920, 1080, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (3840, 2160));
    }

    #[test]
    fn the_step_down_never_repicks_an_oversized_mode() {
        // Neon on #3071: under the ceiling a 1080x1920 box with only 720p
        // within it would otherwise take the 12 MP mode again.
        let formats = formats_at_30(&[(1280, 720), (4032, 3024)]);
        let (choice, target) = super::choose_camera_format_under_ceiling(
            &formats,
            (2160, 3840),
            30,
            Some(super::CAMERA_STEP_DOWN_CEILING),
        )
        .unwrap();
        assert_eq!(target, (1080, 1920));
        assert_eq!((choice.format.width, choice.format.height), (1280, 720));
        // Without a ceiling the 4K-class canvas takes the big mode.
        let (choice, target) =
            super::choose_camera_format_under_ceiling(&formats, (2160, 3840), 30, None).unwrap();
        assert_eq!(target, (2160, 3840));
        assert_eq!((choice.format.width, choice.format.height), (4032, 3024));
        // The Cam Link under its ceiling: 1080p60, never 4K again.
        let (choice, _) = super::choose_camera_format_under_ceiling(
            &cam_link_4k_formats(),
            (3840, 2160),
            60,
            Some(super::CAMERA_STEP_DOWN_CEILING),
        )
        .unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
    }

    #[test]
    fn the_step_down_limit_is_the_ceilings_long_side_not_the_canvas() {
        // Neon on #3071 (r2): after a step-down from 4K, a 1280x720 canvas
        // still takes 1080p (within the 1920x1080 ceiling), not 640x360.
        let formats = formats_at_30(&[(640, 360), (1920, 1080), (3840, 2160)]);
        let (choice, target) = super::choose_camera_format_under_ceiling(
            &formats,
            (1280, 720),
            30,
            Some(super::CAMERA_STEP_DOWN_CEILING),
        )
        .unwrap();
        assert_eq!(target, (1280, 720));
        assert_eq!((choice.format.width, choice.format.height), (1920, 1080));
        // With only 4K above the ceiling, the step-down still keeps it out.
        let formats = formats_at_30(&[(640, 360), (3840, 2160)]);
        let (choice, _) = super::choose_camera_format_under_ceiling(
            &formats,
            (1280, 720),
            30,
            Some(super::CAMERA_STEP_DOWN_CEILING),
        )
        .unwrap();
        assert_eq!((choice.format.width, choice.format.height), (640, 360));
    }

    #[test]
    fn portrait_only_modes_on_a_landscape_canvas_keep_the_most_16_9_picture() {
        let formats = formats_at_30(&[(720, 1280), (1080, 1920)]);
        let choice = choose_camera_format(&formats, 1920, 1080, 30).unwrap();
        assert_eq!((choice.format.width, choice.format.height), (1080, 1920));
    }

    #[test]
    fn srt_camera_never_arms_the_step_down() {
        let id = crate::srt_camera::SRT_CAMERA_ID;
        super::record_negotiated_camera_format(id, 3840, 2160);
        assert!(!super::arm_camera_step_down(id));
        assert_eq!(super::camera_format_ceiling(id), None);
    }

    #[test]
    fn windows_twin_camera_ids_round_trip_and_reject_malformed_hashes() {
        let instance_a = r"usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000";
        let instance_b = r"usb#vid_046d&pid_0892&mi_00#6&3a11c902&0&0000";
        let id_a = windows_dshow_twin_camera_device_id("USB Camera", instance_a);
        let id_b = windows_dshow_twin_camera_device_id("USB Camera", instance_b);
        assert_ne!(id_a, id_b);
        assert_eq!(
            parse_windows_dshow_camera_id(&id_a).as_deref(),
            Some("USB Camera")
        );
        let parsed_a = parse_windows_dshow_camera_identity(&id_a).unwrap();
        assert_eq!(parsed_a.friendly_name, "USB Camera");
        assert_eq!(
            parsed_a.instance_hash.as_deref(),
            Some(windows_pnp_instance_hash(instance_a).as_str())
        );
        // Case-insensitive instance normalization matches MF and dshow links.
        assert_eq!(
            windows_pnp_device_instance_path(
                r"\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL"
            )
            .as_deref(),
            Some(instance_a)
        );
        assert_eq!(
            windows_pnp_device_instance_path(
                r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global"
            )
            .as_deref(),
            Some(instance_a)
        );
        assert_eq!(
            windows_pnp_device_instance_path(
                r"@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{A3FCE0F5}"
            ),
            None
        );
        // Non-English camera names never panic on UTF-8 boundaries.
        for non_ascii in ["USB 视频设备", "USB 摄像头", "Caméra intégrée"] {
            assert_eq!(windows_pnp_device_instance_path(non_ascii), None);
        }
        // Malformed hashes are rejected.
        assert_eq!(
            parse_windows_dshow_camera_identity("camera:windows-dshow:555342~short"),
            None
        );
        assert_eq!(
            parse_windows_dshow_camera_identity("camera:windows-dshow:555342~0123456789ABCDEF"),
            None
        );
        assert_eq!(
            parse_windows_dshow_camera_identity("camera:windows-dshow:~0123456789abcdef"),
            None
        );
    }

    #[test]
    fn windows_mf_discovery_gives_twins_distinct_ids_and_keeps_unique_camera_id() {
        let link_1 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let link_2 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&3A11C902&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let link_unique = r"\\?\USB#VID_046D&PID_085E&MI_00#7&1099ABCD&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";

        // One "USB Camera": keeps today's hex-of-name id so saved scenes work.
        let single = windows_cameras_from_media_foundation(vec![MediaFoundationCameraEntry {
            friendly_name: "USB Camera".to_string(),
            symbolic_link: Some(link_1.to_string()),
        }]);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].id, windows_dshow_camera_device_id("USB Camera"));
        assert_eq!(single[0].status, DeviceStatus::Available);

        // Two "USB Camera"s + one unique "BRIO": twins get distinct instance-path
        // ids, while "BRIO" keeps its legacy hex id.
        let devices = windows_cameras_from_media_foundation(vec![
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(link_1.to_string()),
            },
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(link_2.to_string()),
            },
            MediaFoundationCameraEntry {
                friendly_name: "BRIO".to_string(),
                symbolic_link: Some(link_unique.to_string()),
            },
        ]);
        assert_eq!(devices.len(), 3);
        assert_ne!(devices[0].id, devices[1].id);
        assert!(devices[0].id.contains('~'));
        assert!(devices[1].id.contains('~'));
        assert_eq!(devices[0].status, DeviceStatus::Available);
        assert_eq!(devices[1].status, DeviceStatus::Available);
        assert_eq!(devices[2].id, windows_dshow_camera_device_id("BRIO"));

        // Twins without usable PnP instance paths are refused as unavailable,
        // never given colliding ids or silently guessed.
        let indistinguishable = windows_cameras_from_media_foundation(vec![
            MediaFoundationCameraEntry {
                friendly_name: "Virtual Twin".to_string(),
                symbolic_link: None,
            },
            MediaFoundationCameraEntry {
                friendly_name: "Virtual Twin".to_string(),
                symbolic_link: None,
            },
        ]);
        assert_eq!(indistinguishable.len(), 2);
        assert_ne!(indistinguishable[0].id, indistinguishable[1].id);
        assert_eq!(indistinguishable[0].status, DeviceStatus::Unavailable);
        assert_eq!(indistinguishable[1].status, DeviceStatus::Unavailable);
        assert!(
            indistinguishable[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("could not be told apart")
        );
    }

    #[test]
    fn windows_mf_matching_finds_each_twin_by_instance_path_and_refuses_ambiguous_legacy_id() {
        let link_1 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let link_2 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&3A11C902&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let entries = vec![
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(link_1.to_string()),
            },
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(link_2.to_string()),
            },
        ];
        let devices = windows_cameras_from_media_foundation(entries.clone());
        let id_1 = parse_windows_dshow_camera_identity(&devices[0].id).unwrap();
        let id_2 = parse_windows_dshow_camera_identity(&devices[1].id).unwrap();

        assert_eq!(select_windows_mf_camera_index(&id_1, &entries), Ok(0));
        assert_eq!(select_windows_mf_camera_index(&id_2, &entries), Ok(1));

        // Legacy hex-of-name id resolves when only one camera has that name,
        // and refuses when two twins share it.
        let legacy =
            parse_windows_dshow_camera_identity(&windows_dshow_camera_device_id("USB Camera"))
                .unwrap();
        assert_eq!(
            select_windows_mf_camera_index(&legacy, &entries[..1]),
            Ok(0)
        );
        let err = select_windows_mf_camera_index(&legacy, &entries).unwrap_err();
        let WindowsMfMatchError::Ambiguous(reason) = err else {
            panic!("expected Ambiguous, got {err:?}");
        };
        assert!(
            reason
                .to_ascii_lowercase()
                .contains(WINDOWS_TWIN_REPLUG_HINT),
            "{reason}"
        );

        // Moving twin 1 to another USB port (only twin 2 present) never matches twin 2.
        let moved = select_windows_mf_camera_index(&id_1, &entries[1..]).unwrap_err();
        let WindowsMfMatchError::NotConnected(reason) = moved else {
            panic!("expected NotConnected, got {moved:?}");
        };
        assert!(
            reason
                .to_ascii_lowercase()
                .contains(WINDOWS_TWIN_REPLUG_HINT),
            "{reason}"
        );
    }

    #[test]
    fn macos_twins_with_the_same_name_keep_their_distinct_unique_ids() {
        let result = macos_cameras_from_avfoundation(
            vec![
                MacAvFoundationCameraEntry {
                    unique_id: "0x14200000046d0825".to_string(),
                    localized_name: "USB Camera".to_string(),
                    device_type: "AVCaptureDeviceTypeExternal".to_string(),
                    is_continuity: false,
                    is_system_preferred: false,
                    transport_type: 0x7573_6220,
                    active_format_detail: None,
                    formats: formats_at_30(&[(1920, 1080)]),
                },
                MacAvFoundationCameraEntry {
                    unique_id: "0x14300000046d0825".to_string(),
                    localized_name: "USB Camera".to_string(),
                    device_type: "AVCaptureDeviceTypeExternal".to_string(),
                    is_continuity: false,
                    is_system_preferred: false,
                    transport_type: 0x7573_6220,
                    active_format_detail: None,
                    formats: formats_at_30(&[(1920, 1080)]),
                },
            ],
            NativeCameraPermission::Authorized,
        );
        assert_eq!(result.devices.len(), 2);
        assert_eq!(
            result.devices[0].id,
            native_camera_device_id("0x14200000046d0825")
        );
        assert_eq!(
            result.devices[1].id,
            native_camera_device_id("0x14300000046d0825")
        );
        assert_ne!(result.devices[0].id, result.devices[1].id);
        assert_eq!(
            parse_native_camera_id(&result.devices[0].id).as_deref(),
            Some("0x14200000046d0825")
        );
        assert_eq!(
            parse_native_camera_id(&result.devices[1].id).as_deref(),
            Some("0x14300000046d0825")
        );
    }

    #[test]
    fn windows_sticky_ids_and_alternate_ids_survive_twin_plug_and_unplug() {
        let link_1 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let link_2 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&3A11C902&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let legacy = windows_dshow_camera_device_id("USB Camera");
        let twin_1_id = windows_dshow_twin_camera_device_id(
            "USB Camera",
            &windows_pnp_device_instance_path(link_1).unwrap(),
        );
        let twin_2_id = windows_dshow_twin_camera_device_id(
            "USB Camera",
            &windows_pnp_device_instance_path(link_2).unwrap(),
        );

        let entry_1 = MediaFoundationCameraEntry {
            friendly_name: "USB Camera".to_string(),
            symbolic_link: Some(link_1.to_string()),
        };
        let entry_2 = MediaFoundationCameraEntry {
            friendly_name: "USB Camera".to_string(),
            symbolic_link: Some(link_2.to_string()),
        };

        // 1. Start alone: listed under legacy id with twin_1 as alternate_id.
        let mut state = WindowsCameraStickyIds::default();
        let alone =
            windows_cameras_from_media_foundation_with_state(vec![entry_1.clone()], &mut state);
        assert_eq!(alone[0].id, legacy);
        assert_eq!(alone[0].alternate_id.as_deref(), Some(twin_1_id.as_str()));

        // 2. Plug in twin 2: camera 1 gets twin_1_id + alternate_id = legacy,
        // while twin 2 gets twin_2_id + alternate_id = None (never steals legacy).
        let both = windows_cameras_from_media_foundation_with_state(
            vec![entry_1.clone(), entry_2.clone()],
            &mut state,
        );
        assert_eq!(both[0].id, twin_1_id);
        assert_eq!(both[0].alternate_id.as_deref(), Some(legacy.as_str()));
        assert_eq!(both[1].id, twin_2_id);
        assert_eq!(both[1].alternate_id, None);
        let owner_ctx = state.legacy_owner_context("USB Camera");
        let hash_1 = windows_pnp_instance_hash(&windows_pnp_device_instance_path(link_1).unwrap());
        let hash_2 = windows_pnp_instance_hash(&windows_pnp_device_instance_path(link_2).unwrap());
        assert_eq!(owner_ctx.owner_hash.as_deref(), Some(hash_1.as_str()));
        assert_eq!(owner_ctx.known_other_twin_hashes, vec![hash_2.clone()]);

        // 3. Unplug camera 1: camera 2 keeps its sticky twin_2_id for this run
        // and does NOT claim legacy as alternate_id (camera 1 owned legacy, so
        // camera 2 must never read or overwrite camera 1's low-light prefs or
        // saved scenes).
        let remaining =
            windows_cameras_from_media_foundation_with_state(vec![entry_2.clone()], &mut state);
        assert_eq!(remaining[0].id, twin_2_id);
        assert_eq!(remaining[0].alternate_id, None);
        assert_eq!(state.alternate_id_for(&twin_2_id), None);

        // 3b. MF lookup with legacy_owner_context covers all three cases:
        // (a) both twins plugged in -> resolves owner (index 0)
        // (b) owner unplugged, known twin 2 alone -> refuses
        // (c) owner unplugged, unknown instance (same camera in another port) -> opens
        let legacy_identity = parse_windows_dshow_camera_identity(&legacy).unwrap();
        assert_eq!(
            select_windows_mf_camera_index_with_owner(
                &legacy_identity,
                &[entry_1.clone(), entry_2.clone()],
                &owner_ctx,
            ),
            Ok(0)
        );
        assert!(matches!(
            select_windows_mf_camera_index_with_owner(
                &legacy_identity,
                std::slice::from_ref(&entry_2),
                &owner_ctx,
            ),
            Err(WindowsMfMatchError::NotConnected(_))
        ));
        let entry_other_port = MediaFoundationCameraEntry {
            friendly_name: "USB Camera".to_string(),
            symbolic_link: Some(
                r"\\?\USB#VID_046D&PID_0892&MI_00#6&9999AAAA&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL"
                    .to_string(),
            ),
        };
        assert_eq!(
            select_windows_mf_camera_index_with_owner(
                &legacy_identity,
                &[entry_other_port],
                &owner_ctx,
            ),
            Ok(0)
        );

        // 4. Fresh app launch with both twins: neither claims legacy.
        let fresh_both = windows_cameras_from_media_foundation(vec![entry_1, entry_2.clone()]);
        assert_eq!(fresh_both[0].alternate_id, None);
        assert_eq!(fresh_both[1].alternate_id, None);

        // 5. Fresh app launch with only twin 2: id is legacy, alternate_id is twin_2_id.
        let fresh_alone = windows_cameras_from_media_foundation(vec![entry_2]);
        assert_eq!(fresh_alone[0].id, legacy);
        assert_eq!(
            fresh_alone[0].alternate_id.as_deref(),
            Some(twin_2_id.as_str())
        );
    }
}

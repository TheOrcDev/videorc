use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::process::Command;
use tokio::time::timeout;

use crate::audio::{
    AudioProcessingSettings, list_native_microphones, parse_coreaudio_microphone_id,
    sample_native_audio_meter,
};
use crate::camera_capture::list_native_cameras;
use crate::ffmpeg::resolve_ffmpeg_path;
use crate::process_job::output_owned_tokio;
use crate::protocol::{
    AudioMeterDeviceProbe, AudioMeterDeviceProbeResult, AudioMeterParams, AudioMeterProbeParams,
    AudioMeterResult, AudioMeterStatus, Device, DeviceKind, DeviceList, DeviceStatus,
};
use crate::screen_capture::{list_native_capture_sources, parse_screencapturekit_display_id};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvFoundationDevice {
    pub uid_hex: Option<String>,
    pub index: usize,
    pub name: String,
    pub kind: AvFoundationDeviceKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvFoundationDeviceKind {
    Video,
    Audio,
}

pub async fn list_devices(ffmpeg_path: &str) -> DeviceList {
    let mut list = list_platform_devices(ffmpeg_path).await;
    // Plan 258 S2: the dev-only fixture camera, while `VIDEORC_FIXTURE_CAMERA`
    // names one in a debug build.
    if let Some(device) = crate::camera_fixture::fixture_camera_device() {
        list.devices.push(device);
    }
    // W180: the synthetic microphone (and its alternate) the debug caption and
    // source-switch smokes record from, so the GPUI picker keeps a saved one.
    list.devices.extend(synthetic_microphone_devices(
        cfg!(debug_assertions),
        std::env::var(SYNTHETIC_MICROPHONE_ENV).ok().as_deref(),
        std::env::var(SYNTHETIC_SWITCH_MICROPHONE_ENV)
            .ok()
            .as_deref(),
    ));
    disambiguate_duplicate_camera_labels(&mut list.devices);
    list
}

/// Turns on the synthetic microphone (`audio.rs`,
/// `CAPTION_CONTRACT_TEST_DEVICE_ID`) in a debug build.
const SYNTHETIC_MICROPHONE_ENV: &str = "VIDEORC_CAPTION_CONTRACT_TEST";
/// With it, also turns on the alternate, the id one below.
const SYNTHETIC_SWITCH_MICROPHONE_ENV: &str = "VIDEORC_LIVE_SOURCE_SWITCH_TEST";
/// The synthetic microphone's CoreAudio id. Release builds do not compile the
/// constant in `audio.rs`, so this copy is checked against it in debug builds.
const SYNTHETIC_MICROPHONE_DEVICE_ID: u32 = u32::MAX;
#[cfg(debug_assertions)]
const _: () =
    assert!(crate::audio::CAPTION_CONTRACT_TEST_DEVICE_ID == SYNTHETIC_MICROPHONE_DEVICE_ID);
const SYNTHETIC_MICROPHONE_NAME: &str = "Videorc test microphone";
const SYNTHETIC_SWITCH_MICROPHONE_NAME: &str = "Videorc test microphone 2";

/// Pure: the synthetic microphone rows `devices.list` adds, by the same rules
/// `start_native_audio_source` opens them. Release builds add none. A debug
/// build adds the synthetic microphone while `VIDEORC_CAPTION_CONTRACT_TEST=1`,
/// and its alternate too while `VIDEORC_LIVE_SOURCE_SWITCH_TEST=1` is also set.
fn synthetic_microphone_devices(
    debug_build: bool,
    caption_contract: Option<&str>,
    live_source_switch: Option<&str>,
) -> Vec<Device> {
    if !debug_build || caption_contract != Some("1") {
        return Vec::new();
    }
    let row = |device_id: u32, name: &str, detail: &str| Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        id: format!("microphone:coreaudio:{device_id}"),
        name: name.to_string(),
        kind: DeviceKind::Microphone,
        status: DeviceStatus::Available,
        detail: Some(detail.to_string()),
        width: None,
        height: None,
    };
    let mut devices = vec![row(
        SYNTHETIC_MICROPHONE_DEVICE_ID,
        SYNTHETIC_MICROPHONE_NAME,
        "Dev-only synthetic microphone from VIDEORC_CAPTION_CONTRACT_TEST (debug builds).",
    )];
    if live_source_switch == Some("1") {
        devices.push(row(
            SYNTHETIC_MICROPHONE_DEVICE_ID - 1,
            SYNTHETIC_SWITCH_MICROPHONE_NAME,
            "Dev-only alternate synthetic microphone from VIDEORC_LIVE_SOURCE_SWITCH_TEST (debug builds).",
        ));
    }
    devices
}

/// [`list_devices`] shared between callers that ask at the same time: the
/// `devices.list` command and the device watch go through here.
///
/// One macOS enumeration spawns `ffmpeg -list_devices` (about 1.4 s) and
/// costs `coreaudiod` about half a CPU-second, beside the native camera,
/// microphone and screen lists. The GPUI app asks once per caller (bootstrap,
/// every lag resync, the Settings page's re-reads), and a burst of lags sent
/// eight at once on the owner's Mac (2026-12-08). Callers now share: each one
/// gets a list from an enumeration that started after it asked, so N callers
/// at once cost at most two runs (the one in flight, then one fresh run).
pub async fn list_devices_shared(ffmpeg_path: &str) -> DeviceList {
    static SHARED: FreshSingleFlight<DeviceList> = FreshSingleFlight::new();
    static TALLY: Mutex<EnumerationTally> = Mutex::new(EnumerationTally::new());
    let note = |ran: bool| {
        let summary = TALLY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note(Instant::now(), ran);
        if let Some(summary) = summary {
            tracing::info!(
                runs = summary.runs,
                callers = summary.callers,
                seconds = summary.seconds,
                "[devices] {} device enumerations for {} callers in the last {} s",
                summary.runs,
                summary.callers,
                summary.seconds
            );
        }
    };
    note(false);
    SHARED
        .run(ffmpeg_path, || {
            note(true);
            list_devices(ffmpeg_path)
        })
        .await
}

/// Enumerations per minute, for the log: a minute with
/// [`EnumerationTally::NOTABLE_RUNS`] or more says so once it ends, so a
/// coreaudiod report can be read against the backend log (each run costs
/// coreaudiod about half a CPU-second).
#[derive(Debug)]
pub(crate) struct EnumerationTally {
    started: Option<Instant>,
    runs: u32,
    callers: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnumerationSummary {
    pub runs: u32,
    pub callers: u32,
    pub seconds: u64,
}

impl EnumerationTally {
    const WINDOW: Duration = Duration::from_secs(60);
    const NOTABLE_RUNS: u32 = 3;

    pub(crate) const fn new() -> Self {
        Self {
            started: None,
            runs: 0,
            callers: 0,
        }
    }

    /// One caller (`ran == false`) or one enumeration (`ran == true`). The
    /// first note after a window ends closes it and returns its summary when
    /// it was notable.
    pub(crate) fn note(&mut self, now: Instant, ran: bool) -> Option<EnumerationSummary> {
        let mut closed = None;
        match self.started {
            Some(started) if now.saturating_duration_since(started) >= Self::WINDOW => {
                if self.runs >= Self::NOTABLE_RUNS {
                    closed = Some(EnumerationSummary {
                        runs: self.runs,
                        callers: self.callers,
                        seconds: now.saturating_duration_since(started).as_secs(),
                    });
                }
                *self = Self {
                    started: Some(now),
                    runs: 0,
                    callers: 0,
                };
            }
            Some(_) => {}
            None => self.started = Some(now),
        }
        if ran {
            self.runs += 1;
        } else {
            self.callers += 1;
        }
        closed
    }
}

/// A single flight that never hands out a stale answer: a caller joins a
/// run that started after it asked, or waits for the run in flight and then
/// starts (or joins) one fresh run behind it. Electron's renderer kept the
/// same rule for Refresh (`single-flight-generation.ts`).
pub(crate) struct FreshSingleFlight<T> {
    /// Runs started so far; a run's generation is its number in this count.
    started: std::sync::atomic::AtomicU64,
    /// Held for the whole run, so runs never overlap; keeps the last answer
    /// with its generation and key.
    last: tokio::sync::Mutex<Option<(u64, String, T)>>,
}

impl<T: Clone> FreshSingleFlight<T> {
    pub(crate) const fn new() -> Self {
        Self {
            started: std::sync::atomic::AtomicU64::new(0),
            last: tokio::sync::Mutex::const_new(None),
        }
    }

    pub(crate) async fn run<F, Fut>(&self, key: &str, run: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        use std::sync::atomic::Ordering;
        // Any run numbered past the count now began after this call did.
        let wanted = self.started.load(Ordering::SeqCst) + 1;
        let mut last = self.last.lock().await;
        if let Some((generation, last_key, answer)) = last.as_ref()
            && *generation >= wanted
            && last_key == key
        {
            return answer.clone();
        }
        let generation = self.started.fetch_add(1, Ordering::SeqCst) + 1;
        let answer = run().await;
        *last = Some((generation, key.to_string(), answer.clone()));
        answer
    }
}

async fn list_platform_devices(ffmpeg_path: &str) -> DeviceList {
    // Exactly one arm survives cfg-stripping and becomes the tail expression;
    // `return` here would trip clippy::needless_return on that platform.
    #[cfg(target_os = "macos")]
    {
        list_macos_devices(ffmpeg_path).await
    }

    #[cfg(target_os = "windows")]
    {
        let list = list_windows_devices();
        // Plan 065 (A1): enumerate DirectShow for the capture worker here, off
        // the session-start path, whenever the microphone set changed.
        crate::audio_capture_adapter::warm_dshow_inventory(
            ffmpeg_path,
            available_microphone_names(&list.devices),
        );
        list
    }

    #[cfg(target_os = "linux")]
    {
        list_linux_devices(ffmpeg_path).await
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = ffmpeg_path;
        unsupported_device_list()
    }
}

/// Linux: the portal screen/window entries (Plan 0006, L4), V4L2 cameras
/// (L3), PulseAudio / PipeWire microphones through FFmpeg (L2), and the
/// PipeWire system audio device.
#[cfg(target_os = "linux")]
async fn list_linux_devices(ffmpeg_path: &str) -> DeviceList {
    let native_capture_sources = crate::screen_capture::list_native_capture_sources_checked().await;
    let cameras = list_native_cameras();
    let mut devices = Vec::new();
    let mut warnings = Vec::new();
    warnings.extend(native_capture_sources.warnings);
    devices.extend(native_capture_sources.devices);
    warnings.extend(cameras.warnings);
    devices.extend(cameras.devices);
    let ffmpeg_path = crate::ffmpeg::resolve_ffmpeg_path_ref(Some(ffmpeg_path));
    devices.extend(crate::linux_pulse_audio::list_linux_microphones(&ffmpeg_path).await);
    devices.push(system_audio_device());
    DeviceList { devices, warnings }
}

#[cfg(target_os = "macos")]
async fn list_macos_devices(ffmpeg_path: &str) -> DeviceList {
    let mut devices = Vec::new();
    let mut warnings = Vec::new();

    let native_capture_sources = list_native_capture_sources();
    let screen_capture_permission_required = native_capture_sources.devices.iter().any(|device| {
        matches!(device.kind, DeviceKind::Screen | DeviceKind::Window)
            && device.status == DeviceStatus::PermissionRequired
    });
    warnings.extend(native_capture_sources.warnings);
    devices.extend(preview_ready_native_capture_devices(
        native_capture_sources.devices,
    ));

    let native_microphones = list_native_microphones();
    let native_microphone_available = native_microphones
        .iter()
        .any(|device| device.status == DeviceStatus::Available);
    let native_cameras = list_native_cameras();
    let native_camera_permission_required = native_cameras
        .devices
        .iter()
        .any(|device| device.status == DeviceStatus::PermissionRequired);
    let native_camera_rows_present = !native_cameras.devices.is_empty();
    warnings.extend(native_cameras.warnings);
    devices.extend(native_cameras.devices);
    // Plan 255 D3: the SRT Camera, while its setting is on.
    devices.extend(crate::srt_camera::camera_device(
        &crate::srt_camera::current_state(),
    ));

    let probed = probe_avfoundation_devices_uncached(ffmpeg_path).await;
    if let Ok(av_devices) = probed.as_ref() {
        avfoundation_probe_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .store(ffmpeg_path, av_devices, Instant::now());
    } else {
        invalidate_avfoundation_probe_cache();
    }
    match probed {
        Ok(av_devices) => {
            let screens =
                avfoundation_screen_devices(&av_devices, screen_capture_permission_required);
            if screens.is_empty() {
                devices.push(missing_avfoundation_screen_device());
            } else {
                devices.extend(screens);
            }

            devices.extend(avfoundation_microphone_picker_devices(
                &av_devices,
                native_microphone_available,
            ));

            for device in av_devices {
                match device.kind {
                    AvFoundationDeviceKind::Video => {
                        // Mirror the microphone rule: the FFmpeg fallback rows are
                        // a safety net for when native discovery returns nothing,
                        // not duplicate picker entries beside every native camera.
                        // Plan 214 A5: Videorc Camera is never a source of itself.
                        if !native_camera_rows_present
                            && !device.name.to_lowercase().contains("capture screen")
                            && !crate::virtual_camera::is_videorc_camera_ffmpeg_name(&device.name)
                        {
                            devices.push(Device {
                                app: None,
                                window_title: None,
                                display_uuid: None,
                                alternate_id: None,
                                builtin: None,
                                id: format!("camera:avfoundation:{}", device.index),
                                name: format!("FFmpeg fallback - {}", device.name),
                                kind: DeviceKind::Camera,
                                status: if native_camera_permission_required {
                                    DeviceStatus::PermissionRequired
                                } else {
                                    DeviceStatus::Available
                                },
                                detail: Some(if native_camera_permission_required {
                                    "FFmpeg avfoundation fallback camera path; macOS Camera permission is required."
                                        .to_string()
                                } else {
                                    "FFmpeg avfoundation fallback camera path; native AVFoundation camera discovery is preferred."
                                        .to_string()
                                }),
                                width: None,
                                height: None,
                            });
                        }
                    }
                    // Audio rows are handled by avfoundation_microphone_picker_devices
                    // above; they are hidden entirely while a native CoreAudio
                    // input is available.
                    AvFoundationDeviceKind::Audio => {}
                }
            }
        }
        Err(error) => {
            devices.insert(0, avfoundation_probe_failed_screen_device());
            warnings.push(format!("FFmpeg device probe failed: {error}"));
        }
    }

    devices.extend(native_microphones);
    devices.push(system_audio_device());

    DeviceList { devices, warnings }
}

#[cfg(target_os = "windows")]
fn list_windows_devices() -> DeviceList {
    windows_device_list_from_parts(
        list_native_capture_sources(),
        list_native_cameras(),
        list_native_microphones(),
    )
}

#[cfg(any(test, target_os = "windows"))]
fn available_microphone_names(devices: &[Device]) -> Vec<String> {
    devices
        .iter()
        .filter(|device| {
            device.kind == DeviceKind::Microphone && device.status == DeviceStatus::Available
        })
        .map(|device| device.name.clone())
        .collect()
}

#[cfg(any(test, target_os = "windows"))]
fn windows_device_list_from_parts(
    native_capture_sources: crate::screen_capture::NativeCaptureSources,
    native_cameras: crate::camera_capture::NativeCameraDevices,
    native_microphones: Vec<Device>,
) -> DeviceList {
    let mut devices = Vec::new();
    let mut warnings = Vec::new();

    warnings.extend(native_capture_sources.warnings);
    devices.extend(native_capture_sources.devices);
    warnings.extend(native_cameras.warnings);
    devices.extend(native_cameras.devices);
    devices.extend(native_microphones);
    devices.push(system_audio_device());
    disambiguate_duplicate_camera_labels(&mut devices);

    DeviceList { devices, warnings }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn unsupported_device_list() -> DeviceList {
    let mut devices = Vec::new();
    let mut warnings = Vec::new();

    devices.extend([
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            id: "screen:unsupported-platform".to_string(),
            name: "Primary Display".to_string(),
            kind: DeviceKind::Screen,
            status: DeviceStatus::Unavailable,
            detail: Some("Device probing is only implemented for macOS/Windows.".to_string()),
            width: None,
            height: None,
        },
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            id: "window:unsupported-platform".to_string(),
            name: "Window Capture".to_string(),
            kind: DeviceKind::Window,
            status: DeviceStatus::Unavailable,
            detail: Some("Device probing is only implemented for macOS/Windows.".to_string()),
            width: None,
            height: None,
        },
        system_audio_device(),
    ]);
    warnings.push("Device probing is only implemented for macOS/Windows.".to_string());

    DeviceList { devices, warnings }
}

#[cfg(any(target_os = "macos", test))]
fn preview_ready_native_capture_devices(devices: Vec<Device>) -> Vec<Device> {
    devices
        .into_iter()
        .map(|mut device| {
            if matches!(device.kind, DeviceKind::Screen | DeviceKind::Window)
                && device.status == DeviceStatus::Available
            {
                device.detail = Some(match device.kind {
                    DeviceKind::Screen => {
                        "Native ScreenCaptureKit display is available for native preview. Recording still uses the FFmpeg fallback bridge until the compositor output lands."
                            .to_string()
                    }
                    DeviceKind::Window => {
                        "Native ScreenCaptureKit window is available for native preview. Recording still uses the FFmpeg fallback bridge until the compositor output lands."
                            .to_string()
                    }
                    _ => unreachable!(),
                });
            }
            device
        })
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn avfoundation_screen_devices(
    av_devices: &[AvFoundationDevice],
    screen_capture_permission_required: bool,
) -> Vec<Device> {
    av_devices
        .iter()
        .filter(|device| {
            device.kind == AvFoundationDeviceKind::Video
                && device.name.to_lowercase().contains("capture screen")
        })
        .map(|device| Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            id: format!("screen:avfoundation:{}", device.index),
            name: device.name.clone(),
            kind: DeviceKind::Screen,
            status: if screen_capture_permission_required {
                DeviceStatus::PermissionRequired
            } else {
                DeviceStatus::Available
            },
            detail: Some(if screen_capture_permission_required {
                "FFmpeg avfoundation screen fallback also needs macOS Screen Recording permission; it is not usable while ScreenCaptureKit is permission-blocked."
                    .to_string()
            } else {
                "Capturable FFmpeg avfoundation screen source used by current preview and recording."
                    .to_string()
            }),
            width: None,
            height: None,
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn missing_avfoundation_screen_device() -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        id: "screen:avfoundation-missing".to_string(),
        name: "Primary Display".to_string(),
        kind: DeviceKind::Screen,
        status: DeviceStatus::PermissionRequired,
        detail: Some(
            "FFmpeg did not report a screen device. macOS Screen Recording permission may be missing."
                .to_string(),
        ),
        width: None,
        height: None,
    }
}

#[cfg(target_os = "macos")]
fn avfoundation_probe_failed_screen_device() -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        id: "screen:probe-failed".to_string(),
        name: "Primary Display".to_string(),
        kind: DeviceKind::Screen,
        status: DeviceStatus::Unavailable,
        detail: Some("FFmpeg avfoundation probing failed.".to_string()),
        width: None,
        height: None,
    }
}

/// Stable id of the one system-audio device (plan 069). There is no
/// per-output picker.
pub(crate) const SYSTEM_AUDIO_DEVICE_ID: &str = "system-audio:default";

/// What the platform says about capturing system audio. It comes from a cheap
/// probe that never prompts and never starts a capture stream.
///
/// Each platform constructs a subset of the variants; tests cover all of them.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemAudioSupport {
    /// Capture is supported and its grant is in place.
    Ready,
    /// macOS: system audio rides the Screen Recording grant, which is missing.
    ScreenRecordingPermissionMissing,
    /// Linux: no PipeWire socket at the configured runtime path.
    PipeWireUnavailable,
    /// No system audio capture here (including Windows before build 20348).
    UnsupportedPlatform,
}

/// WASAPI process loopback (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`)
/// shipped in Windows build 20348; every Windows 11 build (22000+) has it.
#[cfg(any(windows, test))]
const WINDOWS_PROCESS_LOOPBACK_MIN_BUILD: u32 = 20_348;

/// Product gate for Windows system audio (plan 069). S8a added the producer
/// (`system_audio_capture_windows.rs`) and S8b routes it into the session
/// audio bus. Setting it false hides the row again and makes Windows sessions
/// ignore the switch (`system_audio_session::system_audio_capable`), so it is
/// the one switch to pull if Windows system audio has to be withdrawn.
#[cfg(any(windows, test))]
const WINDOWS_SYSTEM_AUDIO_SESSIONS_WIRED: bool = true;

/// The Windows probe: Ready when the OS build supports process loopback and
/// sessions can use it. No grant exists to miss; loopback needs none.
#[cfg(any(windows, test))]
fn windows_system_audio_support(build: Option<u32>, sessions_wired: bool) -> SystemAudioSupport {
    let loopback_supported = build.is_some_and(|build| build >= WINDOWS_PROCESS_LOOPBACK_MIN_BUILD);
    if sessions_wired && loopback_supported {
        SystemAudioSupport::Ready
    } else {
        SystemAudioSupport::UnsupportedPlatform
    }
}

/// The real OS build number. `RtlGetVersion` is not subject to the
/// manifest-based version lie `GetVersionEx` tells unmanifested binaries.
#[cfg(windows)]
fn windows_os_build_number() -> Option<u32> {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid, sized OSVERSIONINFOW out pointer.
    let status = unsafe { RtlGetVersion(&mut info) };
    status.is_ok().then_some(info.dwBuildNumber)
}

/// Whether this Windows machine can capture system audio: the device row's
/// probe, read once (the OS build cannot change while the app runs). Sessions
/// use the same answer (`system_audio_session::system_audio_capable`), so the
/// row is shown exactly where a session can mix it.
#[cfg(windows)]
pub(crate) fn windows_system_audio_supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        windows_system_audio_support(
            windows_os_build_number(),
            WINDOWS_SYSTEM_AUDIO_SESSIONS_WIRED,
        ) == SystemAudioSupport::Ready
    })
}

/// Locate the local PipeWire socket without opening a client or a stream.
#[cfg(target_os = "linux")]
pub(crate) fn linux_pipewire_socket() -> Option<std::path::PathBuf> {
    let remote = std::env::var_os("PIPEWIRE_REMOTE");
    let pipewire_dir = std::env::var_os("PIPEWIRE_RUNTIME_DIR");
    let xdg_dir = std::env::var_os("XDG_RUNTIME_DIR");
    // SAFETY: geteuid has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let fallback = std::path::PathBuf::from(format!("/run/user/{uid}"));
    pipewire_socket(
        remote.as_deref(),
        pipewire_dir.as_deref().map(std::path::Path::new),
        xdg_dir.as_deref().map(std::path::Path::new),
        &fallback,
    )
}

#[cfg(target_os = "linux")]
fn pipewire_socket(
    remote: Option<&std::ffi::OsStr>,
    pipewire_dir: Option<&std::path::Path>,
    xdg_dir: Option<&std::path::Path>,
    fallback: &std::path::Path,
) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::FileTypeExt;

    let runtime = [pipewire_dir, xdg_dir]
        .into_iter()
        .flatten()
        .find(|path| !path.as_os_str().is_empty())
        .unwrap_or(fallback);
    let remote = remote
        .filter(|name| !name.is_empty())
        .unwrap_or(std::ffi::OsStr::new("pipewire-0"));
    // An absolute PIPEWIRE_REMOTE supersedes the runtime directory.
    let path = runtime.join(remote);
    std::fs::metadata(&path)
        .is_ok_and(|metadata| metadata.file_type().is_socket())
        .then_some(path)
}

fn system_audio_support() -> SystemAudioSupport {
    #[cfg(target_os = "macos")]
    {
        // ScreenCaptureKit audio uses the Screen Recording grant the app
        // already asks for ("Screen & System Audio Recording"). Preflight only:
        // it neither prompts nor opens a stream, so listing devices stays cheap.
        if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            SystemAudioSupport::Ready
        } else {
            SystemAudioSupport::ScreenRecordingPermissionMissing
        }
    }
    #[cfg(windows)]
    {
        if windows_system_audio_supported() {
            SystemAudioSupport::Ready
        } else {
            SystemAudioSupport::UnsupportedPlatform
        }
    }
    #[cfg(target_os = "linux")]
    {
        if linux_pipewire_socket().is_some() {
            SystemAudioSupport::Ready
        } else {
            SystemAudioSupport::PipeWireUnavailable
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        SystemAudioSupport::UnsupportedPlatform
    }
}

/// The system-audio device row. It stays on the list on every platform: the
/// renderer treats a non-empty device list as "devices loaded"
/// (`app-shell.tsx`), and this row guarantees that on a machine with no
/// camera or microphone.
fn system_audio_device() -> Device {
    system_audio_device_for(system_audio_support())
}

fn system_audio_device_for(support: SystemAudioSupport) -> Device {
    let (status, detail) = match support {
        SystemAudioSupport::Ready => (DeviceStatus::Available, None),
        SystemAudioSupport::ScreenRecordingPermissionMissing => (
            DeviceStatus::PermissionRequired,
            Some(
                "System audio needs the Screen Recording permission. Allow Videorc in System Settings > Privacy & Security > Screen & System Audio Recording."
                    .to_string(),
            ),
        ),
        SystemAudioSupport::PipeWireUnavailable => (
            DeviceStatus::Unavailable,
            Some("System audio capture needs a running PipeWire session.".to_string()),
        ),
        SystemAudioSupport::UnsupportedPlatform => (
            DeviceStatus::Unavailable,
            Some("System audio capture is not supported on this platform yet.".to_string()),
        ),
    };
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        id: SYSTEM_AUDIO_DEVICE_ID.to_string(),
        name: "System audio".to_string(),
        kind: DeviceKind::SystemAudio,
        status,
        detail,
        width: None,
        height: None,
    }
}

pub async fn find_avfoundation_screen_index(ffmpeg_path: &str) -> Option<usize> {
    let devices = probe_avfoundation_devices(ffmpeg_path).await.ok()?;
    avfoundation_screen_index_at_ordinal(&devices, 0)
}

pub async fn find_avfoundation_screen_index_for_native_display_id(
    ffmpeg_path: &str,
    screen_id: &str,
) -> Option<usize> {
    let native_capture_sources = list_native_capture_sources();
    let av_devices = probe_avfoundation_devices(ffmpeg_path).await.ok()?;
    find_avfoundation_screen_index_for_native_display(
        &native_capture_sources.devices,
        &av_devices,
        screen_id,
    )
}

pub fn find_avfoundation_screen_index_for_native_display(
    native_capture_devices: &[Device],
    av_devices: &[AvFoundationDevice],
    screen_id: &str,
) -> Option<usize> {
    let display_id = parse_screencapturekit_display_id(screen_id)?;
    let display_ordinal = native_capture_devices
        .iter()
        .filter(|device| {
            device.kind == DeviceKind::Screen
                && parse_screencapturekit_display_id(&device.id).is_some()
        })
        .position(|device| parse_screencapturekit_display_id(&device.id) == Some(display_id))?;

    avfoundation_screen_index_at_ordinal(av_devices, display_ordinal)
}

fn avfoundation_screen_index_at_ordinal(
    av_devices: &[AvFoundationDevice],
    ordinal: usize,
) -> Option<usize> {
    av_devices
        .iter()
        .filter(|device| {
            device.kind == AvFoundationDeviceKind::Video
                && device.name.to_lowercase().contains("capture screen")
        })
        .nth(ordinal)
        .map(|device| device.index)
}

pub async fn find_avfoundation_camera_index(ffmpeg_path: &str, camera_name: &str) -> Option<usize> {
    let av_devices = probe_avfoundation_devices(ffmpeg_path).await.ok()?;
    find_avfoundation_camera_index_in_devices(&av_devices, camera_name)
}

pub fn find_avfoundation_camera_index_in_devices(
    av_devices: &[AvFoundationDevice],
    camera_name: &str,
) -> Option<usize> {
    if crate::virtual_camera::is_videorc_camera_ffmpeg_name(camera_name) {
        return None;
    }
    let normalized_camera_name = normalize_device_name(camera_name);
    let video_devices = av_devices
        .iter()
        .filter(|device| {
            device.kind == AvFoundationDeviceKind::Video
                && !device.name.to_lowercase().contains("capture screen")
                // Plan 214 A5: a saved id naming Videorc Camera resolves to
                // nothing; never a silent substitute.
                && !crate::virtual_camera::is_videorc_camera_ffmpeg_name(&device.name)
        })
        .collect::<Vec<_>>();

    let exact_matches: Vec<_> = video_devices
        .iter()
        .filter(|device| normalize_device_name(&device.name) == normalized_camera_name)
        .collect();
    if exact_matches.len() > 1 {
        // Two cameras share this exact name; never guess which index to open.
        return None;
    }
    if let Some(device) = exact_matches.first() {
        return Some(device.index);
    }

    let partial_matches: Vec<_> = video_devices
        .iter()
        .filter(|device| {
            let normalized_name = normalize_device_name(&device.name);
            normalized_name.contains(&normalized_camera_name)
                || normalized_camera_name.contains(&normalized_name)
        })
        .collect();
    (partial_matches.len() == 1).then(|| partial_matches[0].index)
}

/// Gives identical cameras distinct picker labels (`"USB Camera (1) · USB …"`,
/// `"USB Camera (2) · USB …"`, plan 279 M1) while leaving every camera with a
/// unique name untouched.
///
/// Idempotent: once twins have distinct labels, a second call changes nothing.
pub(crate) fn disambiguate_duplicate_camera_labels(devices: &mut [Device]) {
    let mut groups: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for (index, device) in devices.iter().enumerate() {
        if device.kind != DeviceKind::Camera {
            continue;
        }
        let trimmed = device.name.trim();
        if trimmed.is_empty() {
            continue;
        }
        groups.entry(trimmed.to_string()).or_default().push(index);
    }

    for (base_name, indices) in groups {
        if indices.len() < 2 {
            continue;
        }
        let ports: Vec<Option<String>> = indices
            .iter()
            .map(|&index| camera_usb_port_label(&devices[index]))
            .collect();
        let mut port_counts: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        for port in ports.iter().flatten() {
            *port_counts.entry(port.as_str()).or_insert(0) += 1;
        }

        for (ordinal, (&index, port)) in indices.iter().zip(ports.iter()).enumerate() {
            let suffix = match port {
                Some(label) if port_counts.get(label.as_str()).copied().unwrap_or(0) == 1 => {
                    format!(" · {label}")
                }
                _ => String::new(),
            };
            devices[index].name = format!("{base_name} ({}){suffix}", ordinal + 1);
        }
    }
}

fn camera_usb_port_label(device: &Device) -> Option<String> {
    // Linux (`by-path` / sysfs `1-2.1`) and macOS (`locationID`) expose real
    // USB bus-port paths. Windows' PnP instance string is internal instance
    // text (or a serial number) rather than a USB port, so Windows twins show
    // plain "(1)" / "(2)" until M4 reads real USB ports via CfgMgr32.
    if let Some(port) = linux_usb_port_label(device) {
        return Some(port);
    }
    macos_usb_port_label(device)
}

fn linux_usb_port_label(device: &Device) -> Option<String> {
    if let Some(detail) = device.detail.as_deref()
        && let Some((_, rest)) = detail.split_once(" · USB ")
    {
        let token: String = rest
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | ':'))
            .collect();
        if !token.is_empty() {
            return Some(format!("USB {token}"));
        }
    }
    let encoded = device
        .id
        .strip_prefix(crate::linux_v4l2_camera::LINUX_V4L2_CAMERA_PREFIX)?;
    let path = String::from_utf8(crate::audio::decode_hex(encoded)?).ok()?;
    let after_usb = path
        .split_once("-usbv2-")
        .or_else(|| path.split_once("-usb-"))
        .map(|(_, rest)| rest)?;
    let port_end = after_usb.find("-video-").unwrap_or(after_usb.len());
    let mut port = &after_usb[..port_end];
    // Strip the trailing USB interface suffix (`:1.0`, `:1.2`).
    if let Some((before_iface, iface)) = port.rsplit_once(':')
        && iface.contains('.')
        && !before_iface.is_empty()
    {
        port = before_iface;
    }
    (!port.is_empty()).then(|| format!("USB {port}"))
}

fn macos_usb_port_label(device: &Device) -> Option<String> {
    let unique_id = crate::camera_capture::parse_native_camera_id(&device.id)?;
    let hex = unique_id
        .strip_prefix("0x")
        .or_else(|| unique_id.strip_prefix("0X"))?;
    // Apple's USB uniqueID packs `(locationID << 32) | (vid << 16) | pid` and
    // drops leading zeros on Apple silicon (`0x100000046d0825`).
    if !(9..=16).contains(&hex.len()) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = u64::from_str_radix(hex, 16).ok()?;
    let location_id = (value >> 32) as u32;
    if location_id == 0 {
        return None;
    }
    let bus = (location_id >> 24) & 0xff;
    let mut hops = Vec::new();
    for shift in [20, 16, 12, 8, 4, 0] {
        let nibble = (location_id >> shift) & 0x0f;
        if nibble == 0 {
            break;
        }
        hops.push(format!("{nibble:x}"));
    }
    if hops.is_empty() {
        Some(format!("USB {bus:02x}"))
    } else {
        Some(format!("USB {bus:02x}-{}", hops.join(".")))
    }
}

fn normalize_device_name(name: &str) -> String {
    let trimmed = name.trim();
    trimmed
        .strip_prefix("Fallback - ")
        .unwrap_or(trimmed)
        .to_lowercase()
}

pub async fn sample_audio_meter(params: AudioMeterParams) -> AudioMeterResult {
    // Linux (L2): FFmpeg reads the PulseAudio/PipeWire source directly. The
    // level is the raw device signal, like the macOS FFmpeg fallback below.
    if let Some(source_name) = params
        .microphone_id
        .as_deref()
        .filter(|_| cfg!(target_os = "linux"))
        .and_then(crate::linux_pulse_audio::parse_linux_pulse_microphone_id)
    {
        let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path);
        // Retest 154 (C4): an unplugged source says so; the check itself is
        // pinned, so it never measures the default (built-in) microphone.
        #[cfg(target_os = "linux")]
        {
            let lister = ffmpeg_path.clone();
            let listing = tokio::task::spawn_blocking(move || {
                crate::linux_pulse_audio::linux_pulse_sources_blocking(&lister)
            })
            .await
            .ok()
            .flatten();
            if crate::linux_pulse_audio::pulse_source_missing(listing.as_deref(), &source_name) {
                return AudioMeterResult {
                    status: AudioMeterStatus::Unavailable,
                    level: None,
                    peak_db: None,
                    mean_db: None,
                    message: Some(
                        crate::linux_pulse_audio::pulse_source_not_connected_message(&source_name),
                    ),
                };
            }
        }
        let mut command = Command::new(&ffmpeg_path);
        command
            .envs(crate::linux_pulse_audio::pulse_pinned_source_env())
            .args(crate::linux_pulse_audio::pulse_meter_args(&source_name));
        return run_ffmpeg_volume_meter_command(&ffmpeg_path, command).await;
    }

    if !cfg!(target_os = "macos") {
        return AudioMeterResult {
            status: AudioMeterStatus::Unavailable,
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some(
                "Audio meter sampling is only implemented for macOS in this spike.".to_string(),
            ),
        };
    }

    let Some(microphone_id) = params.microphone_id.as_deref() else {
        return AudioMeterResult {
            status: AudioMeterStatus::Unavailable,
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some("Select a microphone before running the audio check.".to_string()),
        };
    };

    if let Some(device_id) = parse_coreaudio_microphone_id(microphone_id) {
        return sample_native_audio_meter(
            device_id,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: params.microphone_gain_db,
                muted: params.microphone_muted,
            },
        );
    }

    let Some(uid) = parse_avfoundation_microphone_uid(microphone_id) else {
        return AudioMeterResult {
            status: AudioMeterStatus::Unavailable,
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some(
                "Select the microphone again to confirm its stable device identity.".to_string(),
            ),
        };
    };

    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path);
    run_ffmpeg_volume_meter(
        &ffmpeg_path,
        [
            "-hide_banner",
            "-f",
            "avfoundation",
            "-videorc_audio_uid",
            uid,
            "-t",
            "1",
            "-i",
            "none:none",
            "-af",
            "volumedetect",
            "-f",
            "null",
            "-",
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
    )
    .await
}

/// Runs a bounded FFmpeg `volumedetect` capture and maps its levels.
async fn run_ffmpeg_volume_meter(ffmpeg_path: &str, args: Vec<String>) -> AudioMeterResult {
    let mut command = Command::new(ffmpeg_path);
    command.args(&args);
    run_ffmpeg_volume_meter_command(ffmpeg_path, command).await
}

async fn run_ffmpeg_volume_meter_command(ffmpeg_path: &str, command: Command) -> AudioMeterResult {
    run_ffmpeg_volume_meter_within(ffmpeg_path, command, AUDIO_METER_LIMIT).await
}

/// How long one `volumedetect` capture may run.
const AUDIO_METER_LIMIT: Duration = Duration::from_secs(6);

async fn run_ffmpeg_volume_meter_within(
    ffmpeg_path: &str,
    mut command: Command,
    limit: Duration,
) -> AudioMeterResult {
    // A timed-out capture is killed when its future drops: without
    // `kill_on_drop` FFmpeg kept running (and kept the microphone open)
    // after "timed out", one more per meter check.
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = timeout(limit, output_owned_tokio(&mut command)).await;
    let output = match output {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return AudioMeterResult {
                status: AudioMeterStatus::Unavailable,
                level: None,
                peak_db: None,
                mean_db: None,
                message: Some(format!("Could not run {ffmpeg_path}: {error}")),
            };
        }
        Err(_) => {
            return AudioMeterResult {
                status: AudioMeterStatus::Unavailable,
                level: None,
                peak_db: None,
                mean_db: None,
                message: Some("Audio meter check timed out.".to_string()),
            };
        }
    };

    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    if !output.status.success() {
        return AudioMeterResult {
            status: if text.to_lowercase().contains("permission") {
                AudioMeterStatus::PermissionRequired
            } else {
                AudioMeterStatus::Unavailable
            },
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some(
                first_nonempty_line(&text)
                    .unwrap_or_else(|| "Audio meter check failed.".to_string()),
            ),
        };
    }

    let peak_db = parse_volume_db(&text, "max_volume");
    let mean_db = parse_volume_db(&text, "mean_volume");
    let Some(peak_db) = peak_db else {
        return AudioMeterResult {
            status: AudioMeterStatus::Unavailable,
            level: None,
            peak_db: None,
            mean_db,
            message: Some("FFmpeg did not report audio levels.".to_string()),
        };
    };
    let level = db_to_level(peak_db);
    let silent = peak_db <= -55.0;

    AudioMeterResult {
        status: if silent {
            AudioMeterStatus::Silent
        } else {
            AudioMeterStatus::Ready
        },
        level: Some(level),
        peak_db: Some(peak_db),
        mean_db,
        message: Some(if silent {
            "Microphone signal is very low.".to_string()
        } else {
            "Microphone signal detected.".to_string()
        }),
    }
}

pub async fn sample_native_audio_meters(
    params: AudioMeterProbeParams,
) -> AudioMeterDeviceProbeResult {
    let settings = AudioProcessingSettings {
        noise_suppression: Default::default(),
        gain_db: params.microphone_gain_db,
        muted: params.microphone_muted,
    };
    let probes = list_native_microphones()
        .into_iter()
        .filter_map(|device| {
            let device_id = parse_coreaudio_microphone_id(&device.id)?;
            let result = if device.status == DeviceStatus::Available {
                sample_native_audio_meter(device_id, settings)
            } else {
                AudioMeterResult {
                    status: AudioMeterStatus::Unavailable,
                    level: None,
                    peak_db: None,
                    mean_db: None,
                    message: device.detail.clone(),
                }
            };
            Some(AudioMeterDeviceProbe { device, result })
        })
        .collect();

    AudioMeterDeviceProbeResult {
        sampled_at: chrono::Utc::now().to_rfc3339(),
        probes,
    }
}

/// `ffmpeg -list_devices` costs 300-1500 ms per spawn and the recording start
/// path used to run it up to three times per click. Device identity changes
/// rarely; the cache is refreshed by every full `devices.list` enumeration and
/// invalidated explicitly when the device list changes.
const AVFOUNDATION_PROBE_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct AvFoundationProbeCache {
    entry: Option<AvFoundationProbeCacheEntry>,
}

#[derive(Debug, Clone)]
struct AvFoundationProbeCacheEntry {
    ffmpeg_path: String,
    probed_at: Instant,
    devices: Vec<AvFoundationDevice>,
}

impl AvFoundationProbeCache {
    fn get(
        &self,
        ffmpeg_path: &str,
        now: Instant,
        ttl: Duration,
    ) -> Option<Vec<AvFoundationDevice>> {
        let entry = self.entry.as_ref()?;
        if entry.ffmpeg_path != ffmpeg_path {
            return None;
        }
        if now.saturating_duration_since(entry.probed_at) > ttl {
            return None;
        }
        Some(entry.devices.clone())
    }

    fn store(&mut self, ffmpeg_path: &str, devices: &[AvFoundationDevice], now: Instant) {
        self.entry = Some(AvFoundationProbeCacheEntry {
            ffmpeg_path: ffmpeg_path.to_string(),
            probed_at: now,
            devices: devices.to_vec(),
        });
    }

    #[cfg(any(target_os = "macos", test))]
    fn invalidate(&mut self) {
        self.entry = None;
    }
}

fn avfoundation_probe_cache() -> &'static Mutex<AvFoundationProbeCache> {
    static CACHE: OnceLock<Mutex<AvFoundationProbeCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(AvFoundationProbeCache::default()))
}

/// Drops the cached device probe so the next lookup spawns FFmpeg again. Called
/// whenever the device inventory is known to have changed.
#[cfg(target_os = "macos")]
pub fn invalidate_avfoundation_probe_cache() {
    avfoundation_probe_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .invalidate();
}

/// Cached device probe for the recording start path: identity lookups (screen
/// ordinal, camera name, microphone name) reuse the last enumeration within the
/// TTL instead of paying a fresh FFmpeg spawn per lookup.
pub async fn probe_avfoundation_devices(
    ffmpeg_path: &str,
) -> Result<Vec<AvFoundationDevice>, String> {
    let cached = avfoundation_probe_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(ffmpeg_path, Instant::now(), AVFOUNDATION_PROBE_CACHE_TTL);
    if let Some(devices) = cached {
        return Ok(devices);
    }
    let devices = probe_avfoundation_devices_uncached(ffmpeg_path).await?;
    avfoundation_probe_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .store(ffmpeg_path, &devices, Instant::now());
    Ok(devices)
}

/// How long one `ffmpeg -list_devices` may run before it is stopped.
const AVFOUNDATION_PROBE_TIMEOUT: Duration = Duration::from_secs(6);

/// Always spawns FFmpeg. The device picker uses this so a freshly plugged device
/// appears immediately; its result refreshes the cache for the start path.
pub async fn probe_avfoundation_devices_uncached(
    ffmpeg_path: &str,
) -> Result<Vec<AvFoundationDevice>, String> {
    probe_avfoundation_devices_within(ffmpeg_path, AVFOUNDATION_PROBE_TIMEOUT).await
}

async fn probe_avfoundation_devices_within(
    ffmpeg_path: &str,
    limit: Duration,
) -> Result<Vec<AvFoundationDevice>, String> {
    let mut command = Command::new(ffmpeg_path);
    command
        .args([
            "-hide_banner",
            "-f",
            "avfoundation",
            "-list_devices",
            "true",
            "-i",
            "",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A probe past its timeout is dropped with its future: without this
        // the FFmpeg child lived on, still talking to coreaudiod, and every
        // later list added another (2026-12-08: probes seen alive 26-57 s).
        .kill_on_drop(true);

    let output = timeout(limit, output_owned_tokio(&mut command))
        .await
        .map_err(|_| {
            tracing::warn!(
                timeout_ms = limit.as_millis() as u64,
                "[devices] the FFmpeg device probe timed out; its process was stopped"
            );
            "FFmpeg device probe timed out".to_string()
        })?
        .map_err(|error| format!("Could not run {ffmpeg_path}: {error}"))?;

    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let parsed = parse_avfoundation_devices(&text);

    if parsed.is_empty() {
        Err(if text.trim().is_empty() {
            "FFmpeg returned no avfoundation device output".to_string()
        } else {
            text.lines()
                .next()
                .unwrap_or("No devices found")
                .to_string()
        })
    } else {
        Ok(parsed)
    }
}

fn parse_volume_db(text: &str, label: &str) -> Option<f64> {
    text.lines().find_map(|line| {
        let (_, value) = line.split_once(label)?;
        let value = value.trim().strip_prefix(':')?.trim();
        value.split_whitespace().next()?.parse().ok()
    })
}

fn db_to_level(db: f64) -> f64 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

// FFmpeg avfoundation microphones duplicate every CoreAudio input and exist
// as the internal silent-mic retry path: recording resolves their index by
// exact name to stable identity at session time,
// never through picker rows. Publishing them while a native input was
// available doubled every microphone in the picker and made a broken
// "Fallback - X" row the fresh-profile default, so they are listed only when
// no native CoreAudio input can be selected at all.
#[cfg(any(target_os = "macos", test))]
fn avfoundation_microphone_picker_devices(
    av_devices: &[AvFoundationDevice],
    native_microphone_available: bool,
) -> Vec<Device> {
    if native_microphone_available {
        return Vec::new();
    }
    av_devices
        .iter()
        .filter(|device| device.kind == AvFoundationDeviceKind::Audio)
        .map(avfoundation_microphone_device)
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn avfoundation_microphone_device(device: &AvFoundationDevice) -> Device {
    // The capture worker and meter only open stable UID identities. An
    // index-only row (FFmpeg without the Videorc AVF identity patch) can never
    // record or meter, so it is listed as unavailable with the reason instead
    // of as a selectable dead end.
    let (id, status, detail) = match device.uid_hex.as_ref() {
        Some(uid) => (
            format!("microphone:avfoundation-uid:{uid}"),
            DeviceStatus::Available,
            "FFmpeg avfoundation fallback; native CoreAudio probe did not return an available input.",
        ),
        None => (
            format!("microphone:avfoundation:{}", device.index),
            DeviceStatus::Unavailable,
            "This FFmpeg build cannot report a stable microphone identity. Rebuild the bundled FFmpeg with the Videorc AVF capture clock patch.",
        ),
    };
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        id,
        name: device.name.clone(),
        kind: DeviceKind::Microphone,
        status,
        detail: Some(detail.to_string()),
        width: None,
        height: None,
    }
}

fn first_nonempty_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

pub fn parse_avfoundation_devices(text: &str) -> Vec<AvFoundationDevice> {
    let mut section: Option<AvFoundationDeviceKind> = None;
    let mut devices = Vec::new();
    let mut identities = std::collections::BTreeMap::<usize, Vec<String>>::new();

    for line in text.lines() {
        if let Some((_, fields)) = line.split_once("VIDEORC_AVF_DEVICE ") {
            let index = fields
                .split_whitespace()
                .find_map(|field| field.strip_prefix("index="))
                .and_then(|value| value.parse::<usize>().ok());
            let uid = fields
                .split_whitespace()
                .find_map(|field| field.strip_prefix("uid_hex="))
                .filter(|uid| valid_avfoundation_uid_hex(uid));
            if let (Some(index), Some(uid)) = (index, uid) {
                identities.entry(index).or_default().push(uid.into());
            }
            continue;
        }
        if line.contains("AVFoundation video devices") {
            section = Some(AvFoundationDeviceKind::Video);
            continue;
        }

        if line.contains("AVFoundation audio devices") {
            section = Some(AvFoundationDeviceKind::Audio);
            continue;
        }

        let Some(kind) = section.clone() else {
            continue;
        };

        if let Some((index, name)) = parse_indexed_device_line(line) {
            devices.push(AvFoundationDevice {
                index,
                name,
                kind,
                uid_hex: None,
            });
        }
    }

    for device in &mut devices {
        if device.kind == AvFoundationDeviceKind::Audio
            && let Some(identities) = identities.get(&device.index)
            && identities.len() == 1
        {
            device.uid_hex = Some(identities[0].clone());
        }
    }
    devices
}

pub(crate) fn valid_avfoundation_uid_hex(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 2048
        && uid.len().is_multiple_of(2)
        && uid
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn parse_avfoundation_microphone_uid(id: &str) -> Option<&str> {
    id.strip_prefix("microphone:avfoundation-uid:")
        .filter(|uid| valid_avfoundation_uid_hex(uid))
}

pub(crate) async fn find_avfoundation_microphone_uid_for_native_name(
    ffmpeg: &str,
    name: &str,
) -> Option<String> {
    let devices = probe_avfoundation_devices_uncached(ffmpeg).await.ok()?;
    avfoundation_microphone_uid_for_name(&devices, name)
}

fn avfoundation_microphone_uid_for_name(
    devices: &[AvFoundationDevice],
    name: &str,
) -> Option<String> {
    let matches: Vec<_> = devices
        .iter()
        .filter(|device| {
            device.kind == AvFoundationDeviceKind::Audio
                && normalize_device_name(&device.name) == normalize_device_name(name)
        })
        .collect();
    if matches.len() != 1 {
        return None;
    }
    matches[0].uid_hex.clone()
}

fn parse_indexed_device_line(line: &str) -> Option<(usize, String)> {
    let marker = "] [";
    let after_marker = line.split(marker).nth(1)?;
    let closing_bracket = after_marker.find(']')?;
    let index = after_marker[..closing_bracket].parse().ok()?;
    let name = after_marker[closing_bracket + 1..].trim();

    if name.is_empty() {
        None
    } else {
        Some((index, name.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(devices: &[Device]) -> Vec<&str> {
        devices.iter().map(|device| device.id.as_str()).collect()
    }

    /// A meter capture that outlives its limit is killed, not left running
    /// with the microphone open after "timed out".
    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_audio_meter_capture_does_not_outlive_its_check() {
        use crate::process_job::hung_child;
        let (command, pid_file) = hung_child::command("meter");
        let result =
            run_ffmpeg_volume_meter_within("ffmpeg", command, Duration::from_millis(400)).await;
        assert_eq!(result.status, AudioMeterStatus::Unavailable);
        assert_eq!(
            result.message.as_deref(),
            Some("Audio meter check timed out.")
        );
        let pid = hung_child::pid(&pid_file);
        assert!(
            hung_child::gone_within(pid, Duration::from_secs(3)).await,
            "the timed-out capture {pid} is still running"
        );
    }

    /// W180: with the caption contract env on, a debug build lists the
    /// synthetic microphone as an available microphone; with the source
    /// switch env too, its alternate as well.
    #[test]
    fn the_synthetic_microphones_are_listed_while_their_env_is_on() {
        let one = synthetic_microphone_devices(true, Some("1"), None);
        assert_eq!(ids(&one), ["microphone:coreaudio:4294967295"]);
        assert_eq!(one[0].name, "Videorc test microphone");
        assert_eq!(one[0].kind, DeviceKind::Microphone);
        assert_eq!(one[0].status, DeviceStatus::Available);
        assert_eq!(
            parse_coreaudio_microphone_id(&one[0].id),
            Some(SYNTHETIC_MICROPHONE_DEVICE_ID)
        );

        let two = synthetic_microphone_devices(true, Some("1"), Some("1"));
        assert_eq!(
            ids(&two),
            [
                "microphone:coreaudio:4294967295",
                "microphone:coreaudio:4294967294"
            ]
        );
        assert!(
            two.iter()
                .all(|device| device.kind == DeviceKind::Microphone
                    && device.status == DeviceStatus::Available)
        );
        assert_ne!(two[0].name, two[1].name);
    }

    /// Without `VIDEORC_CAPTION_CONTRACT_TEST=1` nothing is added, even with
    /// the source switch env on (the backend would refuse to open either).
    #[test]
    fn nothing_extra_is_listed_without_the_env() {
        for (caption, switch) in [
            (None, None),
            (None, Some("1")),
            (Some("0"), Some("1")),
            (Some(""), None),
            (Some("true"), Some("1")),
        ] {
            assert!(
                synthetic_microphone_devices(true, caption, switch).is_empty(),
                "{caption:?} {switch:?}"
            );
        }
    }

    /// A release build never lists either synthetic microphone.
    #[test]
    fn release_builds_never_list_the_synthetic_microphones() {
        for (caption, switch) in [(Some("1"), None), (Some("1"), Some("1")), (None, Some("1"))] {
            assert!(synthetic_microphone_devices(false, caption, switch).is_empty());
        }
    }

    /// Eight callers during one enumeration (the owner's lag burst, 12-08)
    /// cost two runs, not eight, and none gets the run that began first.
    #[tokio::test]
    async fn callers_during_a_run_share_one_fresh_run_behind_it() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        let flight = Arc::new(FreshSingleFlight::<u64>::new());
        let runs = Arc::new(AtomicU64::new(0));
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let first = {
            let (flight, runs) = (flight.clone(), runs.clone());
            tokio::spawn(async move {
                flight
                    .run("ffmpeg", || async move {
                        let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
                        held.await.ok();
                        n
                    })
                    .await
            })
        };
        while runs.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        let late: Vec<_> = (0..7)
            .map(|_| {
                let (flight, runs) = (flight.clone(), runs.clone());
                tokio::spawn(async move {
                    flight
                        .run("ffmpeg", || async move {
                            runs.fetch_add(1, Ordering::SeqCst) + 1
                        })
                        .await
                })
            })
            .collect();
        // Let every late caller ask (and park on the run in flight) first.
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        release.send(()).unwrap();
        assert_eq!(first.await.unwrap(), 1);
        for caller in late {
            // Every later caller asked after run 1 began: it gets run 2.
            assert_eq!(caller.await.unwrap(), 2);
        }
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_tally_reports_a_minute_with_three_or_more_enumerations_once() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut tally = EnumerationTally::new();
        for secs in [0, 10, 20] {
            assert_eq!(tally.note(at(secs), false), None);
            assert_eq!(tally.note(at(secs), true), None);
        }
        assert_eq!(tally.note(at(25), false), None);
        assert_eq!(
            tally.note(at(61), false),
            Some(EnumerationSummary {
                runs: 3,
                callers: 4,
                seconds: 61
            })
        );
        // A quiet minute (two runs) says nothing.
        assert_eq!(tally.note(at(70), true), None);
        assert_eq!(tally.note(at(121), true), None);
        assert_eq!(tally.note(at(200), false), None);
    }

    /// A probe past its time limit is stopped, not left running: the owner's
    /// Mac showed `-list_devices` children alive 26-57 s (2026-12-08).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_device_probe_stops_its_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("videorc-probe-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = dir.join("hanging-ffmpeg");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let error =
            probe_avfoundation_devices_within(script.to_str().unwrap(), Duration::from_millis(800))
                .await
                .unwrap_err();
        assert_eq!(error, "FFmpeg device probe timed out");
        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .to_string();
        // Running = listed and not a zombie (a killed child not yet reaped).
        let alive = || {
            std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid])
                .output()
                .is_ok_and(|out| {
                    let stat = String::from_utf8_lossy(&out.stdout);
                    let stat = stat.trim();
                    !stat.is_empty() && !stat.starts_with('Z')
                })
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let still_alive = alive();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!still_alive, "the timed-out probe {pid} is still running");
    }

    #[tokio::test]
    async fn a_caller_after_a_finished_run_or_with_another_ffmpeg_runs_again() {
        let flight = FreshSingleFlight::<u32>::new();
        assert_eq!(flight.run("a", || async { 1 }).await, 1);
        // Finished before this call: never reused.
        assert_eq!(flight.run("a", || async { 2 }).await, 2);
        assert_eq!(flight.run("b", || async { 3 }).await, 3);
    }

    fn probe_fixture() -> Vec<AvFoundationDevice> {
        vec![AvFoundationDevice {
            uid_hex: None,
            index: 0,
            name: "FaceTime HD Camera".to_string(),
            kind: AvFoundationDeviceKind::Video,
        }]
    }

    #[test]
    fn probe_cache_serves_within_ttl_for_the_same_ffmpeg_and_expires_after() {
        let mut cache = AvFoundationProbeCache::default();
        let now = Instant::now();
        assert!(cache.get("ffmpeg", now, Duration::from_secs(30)).is_none());

        cache.store("ffmpeg", &probe_fixture(), now);
        assert_eq!(
            cache.get(
                "ffmpeg",
                now + Duration::from_secs(29),
                Duration::from_secs(30)
            ),
            Some(probe_fixture())
        );
        assert!(
            cache
                .get(
                    "ffmpeg",
                    now + Duration::from_secs(31),
                    Duration::from_secs(30)
                )
                .is_none(),
            "stale probes must not be served"
        );
    }

    #[test]
    fn probe_cache_is_keyed_by_ffmpeg_path_and_invalidates() {
        let mut cache = AvFoundationProbeCache::default();
        let now = Instant::now();
        cache.store("/bundled/ffmpeg", &probe_fixture(), now);
        assert!(
            cache
                .get("/other/ffmpeg", now, Duration::from_secs(30))
                .is_none(),
            "a different FFmpeg binary enumerates independently"
        );
        cache.invalidate();
        assert!(
            cache
                .get("/bundled/ffmpeg", now, Duration::from_secs(30))
                .is_none()
        );
    }

    #[test]
    fn parses_avfoundation_device_listing() {
        let text = r#"
[AVFoundation indev @ 0x123] AVFoundation video devices:
[AVFoundation indev @ 0x123] [0] FaceTime HD Camera
[AVFoundation indev @ 0x123] [1] Capture screen 0
[AVFoundation indev @ 0x123] AVFoundation audio devices:
[AVFoundation indev @ 0x123] [0] MacBook Pro Microphone
"#;

        let devices = parse_avfoundation_devices(text);

        assert_eq!(
            devices,
            vec![
                AvFoundationDevice {
                    uid_hex: None,
                    index: 0,
                    name: "FaceTime HD Camera".to_string(),
                    kind: AvFoundationDeviceKind::Video,
                },
                AvFoundationDevice {
                    uid_hex: None,
                    index: 1,
                    name: "Capture screen 0".to_string(),
                    kind: AvFoundationDeviceKind::Video,
                },
                AvFoundationDevice {
                    uid_hex: None,
                    index: 0,
                    name: "MacBook Pro Microphone".to_string(),
                    kind: AvFoundationDeviceKind::Audio,
                },
            ]
        );
    }

    #[test]
    fn avfoundation_microphones_are_hidden_from_picker_when_native_exists() {
        let av_devices = vec![
            AvFoundationDevice {
                uid_hex: None,
                index: 0,
                name: "FaceTime HD Camera".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
            AvFoundationDevice {
                uid_hex: None,
                index: 2,
                name: "MacBook Pro Microphone".to_string(),
                kind: AvFoundationDeviceKind::Audio,
            },
        ];

        // With a native CoreAudio input available, no avfoundation microphone
        // may reach the picker; the silent-mic retry path resolves the ffmpeg
        // index by name at session time instead.
        assert!(avfoundation_microphone_picker_devices(&av_devices, true).is_empty());
    }

    #[test]
    fn avfoundation_microphones_are_listed_plain_when_native_is_unavailable() {
        let av_devices = vec![
            AvFoundationDevice {
                uid_hex: None,
                index: 0,
                name: "FaceTime HD Camera".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
            AvFoundationDevice {
                uid_hex: None,
                index: 2,
                name: "MacBook Pro Microphone".to_string(),
                kind: AvFoundationDeviceKind::Audio,
            },
        ];

        let devices = avfoundation_microphone_picker_devices(&av_devices, false);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "microphone:avfoundation:2");
        assert_eq!(devices[0].name, "MacBook Pro Microphone");
        // No stable identity: the worker and meter reject index IDs, so the
        // row must not be offered as a selectable microphone.
        assert_eq!(devices[0].status, DeviceStatus::Unavailable);
        assert!(
            devices[0]
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("stable microphone identity")
        );

        let mut with_uid = av_devices.clone();
        with_uid[1].uid_hex = Some("6d6963".into());
        let devices = avfoundation_microphone_picker_devices(&with_uid, false);
        assert_eq!(devices[0].id, "microphone:avfoundation-uid:6d6963");
        assert_eq!(devices[0].status, DeviceStatus::Available);
        assert!(
            devices[0]
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("native CoreAudio probe did not return")
        );
    }

    #[test]
    fn stable_microphone_identity_survives_index_reorder_and_rejects_ambiguous_names() {
        let listing = "[avf] AVFoundation audio devices:\n[avf] [1] Desk microphone\n[avf] VIDEORC_AVF_DEVICE index=1 uid_hex=6465736b\n";
        let original = parse_avfoundation_devices(listing);
        let reordered = parse_avfoundation_devices(
            &listing.replace("[1]", "[3]").replace("index=1", "index=3"),
        );
        assert_eq!(
            avfoundation_microphone_device(&original[0]).id,
            "microphone:avfoundation-uid:6465736b"
        );
        assert_eq!(
            avfoundation_microphone_device(&original[0]).id,
            avfoundation_microphone_device(&reordered[0]).id
        );
        assert_eq!(
            avfoundation_microphone_uid_for_name(&original, "Desk microphone"),
            Some("6465736b".into())
        );
        assert_eq!(
            avfoundation_microphone_uid_for_name(&original, "Desk"),
            None
        );
        let mut duplicate = original.clone();
        duplicate.extend(reordered);
        assert_eq!(
            avfoundation_microphone_uid_for_name(&duplicate, "Desk microphone"),
            None
        );
        let ambiguous = parse_avfoundation_devices(&format!(
            "{listing}[avf] VIDEORC_AVF_DEVICE index=1 uid_hex=6f74686572\n"
        ));
        assert_eq!(ambiguous[0].uid_hex, None);
        for invalid in ["", "a", "AA", "zz", "aa:video=1"] {
            assert!(!valid_avfoundation_uid_hex(invalid));
        }
    }

    #[test]
    fn native_screen_and_window_sources_are_selectable_for_preview() {
        let devices = preview_ready_native_capture_devices(vec![
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "screen:screencapturekit:1".to_string(),
                name: "Display 1".to_string(),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "window:screencapturekit:42".to_string(),
                name: "Editor".to_string(),
                kind: DeviceKind::Window,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "camera:native".to_string(),
                name: "Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
        ]);

        assert_eq!(devices[0].status, DeviceStatus::Available);
        assert_eq!(devices[1].status, DeviceStatus::Available);
        assert_eq!(devices[2].status, DeviceStatus::Available);
        assert!(
            devices[0]
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("native preview")
        );
    }

    #[test]
    fn windows_devices_expose_native_rows_without_avfoundation_fallbacks() {
        let devices = windows_device_list_from_parts(
            crate::screen_capture::NativeCaptureSources {
                devices: vec![Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    id: "screen:dxgi:0000000000000001:0".to_string(),
                    name: "Display 1".to_string(),
                    kind: DeviceKind::Screen,
                    status: DeviceStatus::Available,
                    detail: Some("Windows DXGI output DISPLAY1.".to_string()),
                    width: Some(1920),
                    height: Some(1080),
                }],
                warnings: vec!["screen warning".to_string()],
            },
            crate::camera_capture::NativeCameraDevices {
                devices: vec![Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    id: "camera:windows-dshow:5553422043616d657261".to_string(),
                    name: "USB Camera".to_string(),
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Available,
                    detail: None,
                    width: None,
                    height: None,
                }],
                warnings: vec!["camera warning".to_string()],
            },
            vec![Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "microphone:windows-dshow:4d6963726f70686f6e65204172726179".to_string(),
                name: "Microphone Array".to_string(),
                kind: DeviceKind::Microphone,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            }],
        );

        assert_eq!(
            devices
                .devices
                .iter()
                .map(|device| device.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "screen:dxgi:0000000000000001:0",
                "camera:windows-dshow:5553422043616d657261",
                "microphone:windows-dshow:4d6963726f70686f6e65204172726179",
                "system-audio:default",
            ]
        );
        assert_eq!(
            devices.warnings,
            vec!["screen warning".to_string(), "camera warning".to_string()]
        );
        // Only available microphones key the capture worker's inventory warm-up.
        assert_eq!(
            available_microphone_names(&devices.devices),
            vec!["Microphone Array".to_string()]
        );
    }

    #[test]
    fn system_audio_device_maps_each_probe_result_to_a_device_status() {
        let ready = system_audio_device_for(SystemAudioSupport::Ready);
        assert_eq!(ready.id, "system-audio:default");
        assert_eq!(ready.name, "System audio");
        assert_eq!(ready.kind, DeviceKind::SystemAudio);
        assert_eq!(ready.status, DeviceStatus::Available);
        assert_eq!(ready.detail, None);

        let missing = system_audio_device_for(SystemAudioSupport::ScreenRecordingPermissionMissing);
        assert_eq!(missing.id, "system-audio:default");
        assert_eq!(missing.status, DeviceStatus::PermissionRequired);
        assert!(
            missing
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("Screen Recording")),
            "the permission row must name the grant: {missing:?}"
        );

        let unsupported = system_audio_device_for(SystemAudioSupport::UnsupportedPlatform);
        assert_eq!(unsupported.id, "system-audio:default");
        assert_eq!(unsupported.status, DeviceStatus::Unavailable);
        assert!(unsupported.detail.is_some());

        let pipewire = system_audio_device_for(SystemAudioSupport::PipeWireUnavailable);
        assert_eq!(pipewire.status, DeviceStatus::Unavailable);
        assert!(pipewire.detail.as_deref().unwrap().contains("PipeWire"));

        for device in [ready, missing, unsupported, pipewire] {
            let detail = device.detail.clone().unwrap_or_default();
            assert!(
                !detail.contains('\u{2014}'),
                "no em dashes in copy: {detail}"
            );
            let wire = serde_json::to_value(&device).unwrap();
            assert_eq!(wire["id"], "system-audio:default");
            assert_eq!(wire["kind"], "system-audio");
        }
    }

    #[test]
    fn windows_system_audio_is_ready_only_on_loopback_builds_once_sessions_are_wired() {
        // Windows 11 (22000+) and Server 2022 (20348) support process loopback.
        for build in [20_348, 22_000, 22_631, 26_100] {
            assert_eq!(
                windows_system_audio_support(Some(build), true),
                SystemAudioSupport::Ready,
                "build {build}"
            );
            assert_eq!(
                system_audio_device_for(windows_system_audio_support(Some(build), true)).status,
                DeviceStatus::Available
            );
        }
        // Older Windows 10, or an unreadable build: hidden, never a grant ask.
        for build in [None, Some(19_045), Some(20_347)] {
            assert_eq!(
                windows_system_audio_support(build, true),
                SystemAudioSupport::UnsupportedPlatform,
                "build {build:?}"
            );
        }
        // S8b wired sessions: the shipped gate is on, so a Windows 11 build
        // reports Available and the row appears.
        const { assert!(WINDOWS_SYSTEM_AUDIO_SESSIONS_WIRED) };
        assert_eq!(
            system_audio_device_for(windows_system_audio_support(
                Some(26_100),
                WINDOWS_SYSTEM_AUDIO_SESSIONS_WIRED
            ))
            .status,
            DeviceStatus::Available
        );
        // Pulling the gate hides the row on every build.
        for build in [20_348, 26_100] {
            assert_eq!(
                windows_system_audio_support(Some(build), false),
                SystemAudioSupport::UnsupportedPlatform,
                "build {build}"
            );
        }
    }

    #[test]
    fn system_audio_device_status_comes_from_the_platform_probe() {
        let device = system_audio_device();
        assert_eq!(device.id, "system-audio:default");
        assert_eq!(device.kind, DeviceKind::SystemAudio);
        #[cfg(target_os = "macos")]
        assert!(
            matches!(
                device.status,
                DeviceStatus::Available | DeviceStatus::PermissionRequired
            ),
            "macOS reports the Screen Recording preflight, never a permanent Unavailable: {device:?}"
        );
        // Windows: Available on process-loopback builds (20348+, every
        // Windows 11), hidden before; loopback has no grant to ask for.
        #[cfg(windows)]
        assert_eq!(
            device.status,
            match windows_os_build_number() {
                Some(build) if build >= WINDOWS_PROCESS_LOOPBACK_MIN_BUILD =>
                    DeviceStatus::Available,
                _ => DeviceStatus::Unavailable,
            },
            "{device:?}"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            device.status,
            if linux_pipewire_socket().is_some() {
                DeviceStatus::Available
            } else {
                DeviceStatus::Unavailable
            }
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        assert_eq!(device.status, DeviceStatus::Unavailable);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_runtime_probe_resolves_the_configured_local_socket() {
        use std::ffi::OsStr;
        use std::os::unix::net::UnixListener;

        let root = crate::test_temp_dir::TestTempDir::new("pw-socket");
        let xdg = root.join("xdg");
        let pipewire = root.join("pw");
        std::fs::create_dir(&xdg).unwrap();
        std::fs::create_dir(&pipewire).unwrap();
        let default = xdg.join("pipewire-0");
        let custom = pipewire.join("custom");
        let fallback = root.join("pipewire-0");
        let _default = UnixListener::bind(&default).unwrap();
        let _custom = UnixListener::bind(&custom).unwrap();
        let _fallback = UnixListener::bind(&fallback).unwrap();

        assert_eq!(
            pipewire_socket(None, None, Some(&xdg), &root),
            Some(default)
        );
        assert_eq!(pipewire_socket(None, None, None, &root), Some(fallback));
        assert_eq!(
            pipewire_socket(
                Some(OsStr::new("custom")),
                Some(&pipewire),
                Some(&xdg),
                &root
            ),
            Some(custom.clone())
        );
        assert_eq!(
            pipewire_socket(Some(custom.as_os_str()), None, Some(&xdg), &root),
            Some(custom)
        );
        assert_eq!(
            pipewire_socket(None, Some(&pipewire), Some(&xdg), &root),
            None
        );
        assert_eq!(
            pipewire_socket(Some(OsStr::new("missing")), None, Some(&xdg), &root),
            None
        );
        std::fs::write(pipewire.join("pipewire-0"), b"regular file").unwrap();
        assert_eq!(pipewire_socket(None, None, Some(&pipewire), &root), None);
    }

    #[test]
    fn avfoundation_screen_sources_are_selectable() {
        let devices = avfoundation_screen_devices(
            &[
                AvFoundationDevice {
                    uid_hex: None,
                    index: 1,
                    name: "Capture screen 0".to_string(),
                    kind: AvFoundationDeviceKind::Video,
                },
                AvFoundationDevice {
                    uid_hex: None,
                    index: 2,
                    name: "FaceTime HD Camera".to_string(),
                    kind: AvFoundationDeviceKind::Video,
                },
            ],
            false,
        );

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "screen:avfoundation:1");
        assert_eq!(devices[0].status, DeviceStatus::Available);
    }

    #[test]
    fn avfoundation_screen_sources_require_screen_recording_permission_too() {
        let devices = avfoundation_screen_devices(
            &[AvFoundationDevice {
                uid_hex: None,
                index: 1,
                name: "Capture screen 0".to_string(),
                kind: AvFoundationDeviceKind::Video,
            }],
            true,
        );

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "screen:avfoundation:1");
        assert_eq!(devices[0].status, DeviceStatus::PermissionRequired);
        assert!(
            devices[0]
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("Screen Recording permission")
        );
    }

    #[test]
    fn native_second_display_maps_to_second_avfoundation_capture_screen() {
        let native_capture_devices = vec![
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "screen:screencapturekit:111".to_string(),
                name: "Display 1".to_string(),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "screen:screencapturekit:222".to_string(),
                name: "Display 2".to_string(),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
        ];
        let av_devices = vec![
            AvFoundationDevice {
                uid_hex: None,
                index: 3,
                name: "Capture screen 0".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
            AvFoundationDevice {
                uid_hex: None,
                index: 7,
                name: "Capture screen 1".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
        ];

        assert_eq!(
            find_avfoundation_screen_index_for_native_display(
                &native_capture_devices,
                &av_devices,
                "screen:screencapturekit:222",
            ),
            Some(7)
        );
    }

    #[test]
    fn parses_audio_meter_volume_output() {
        let text = r#"
[Parsed_volumedetect_0 @ 0x123] mean_volume: -28.8 dB
[Parsed_volumedetect_0 @ 0x123] max_volume: -9.4 dB
"#;

        assert_eq!(parse_volume_db(text, "mean_volume"), Some(-28.8));
        assert_eq!(parse_volume_db(text, "max_volume"), Some(-9.4));
        assert!(db_to_level(-9.4) > 0.8);
        assert_eq!(db_to_level(-80.0), 0.0);
    }

    #[test]
    fn duplicate_camera_labels_number_twins_with_their_usb_ports_and_leave_unique_cameras_alone() {
        let mut windows_devices = vec![
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "camera:windows-dshow:5553422043616d657261~1111111111111111".to_string(),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: Some(
                    r"Windows MediaFoundation camera `USB Camera`. Recording uses dshow device `\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global`."
                        .to_string(),
                ),
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "camera:windows-dshow:5553422043616d657261~2222222222222222".to_string(),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: Some(
                    r"Windows MediaFoundation camera `USB Camera`. Recording uses dshow device `\\?\usb#vid_046d&pid_0892&mi_00#6&3a11c902&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global`."
                        .to_string(),
                ),
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: "camera:windows-dshow:4661636554696d65".to_string(),
                name: "FaceTime".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
        ];
        disambiguate_duplicate_camera_labels(&mut windows_devices);
        assert_eq!(windows_devices[0].name, "USB Camera (1)");
        assert_eq!(windows_devices[1].name, "USB Camera (2)");
        assert_eq!(windows_devices[2].name, "FaceTime");
        // Calling a second time is a no-op.
        disambiguate_duplicate_camera_labels(&mut windows_devices);
        assert_eq!(windows_devices[0].name, "USB Camera (1)");
        assert_eq!(windows_devices[1].name, "USB Camera (2)");

        // Non-English Windows twin names never panic and get numbered cleanly.
        for name in ["USB 视频设备", "USB 摄像头", "Caméra intégrée"] {
            let mut intl = vec![
                Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    id: "camera:windows-dshow:aaaa~1111111111111111".to_string(),
                    name: name.to_string(),
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Available,
                    detail: Some(format!("Windows MediaFoundation camera `{name}`.")),
                    width: None,
                    height: None,
                },
                Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    id: "camera:windows-dshow:aaaa~2222222222222222".to_string(),
                    name: name.to_string(),
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Available,
                    detail: Some(format!("Windows MediaFoundation camera `{name}`.")),
                    width: None,
                    height: None,
                },
            ];
            disambiguate_duplicate_camera_labels(&mut intl);
            assert_eq!(intl[0].name, format!("{name} (1)"));
            assert_eq!(intl[1].name, format!("{name} (2)"));
        }

        let mut linux_devices = vec![
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: crate::linux_v4l2_camera::linux_v4l2_camera_id(
                    "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:2.1:1.0-video-index0",
                ),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: Some("V4L2 /dev/video0 · USB 1-2.1".to_string()),
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                id: crate::linux_v4l2_camera::linux_v4l2_camera_id(
                    "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:3:1.0-video-index0",
                ),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: Some("V4L2 /dev/video2 · USB 1-3".to_string()),
                width: None,
                height: None,
            },
        ];
        disambiguate_duplicate_camera_labels(&mut linux_devices);
        assert_eq!(linux_devices[0].name, "USB Camera (1) · USB 1-2.1");
        assert_eq!(linux_devices[1].name, "USB Camera (2) · USB 1-3");

        let mut macos_devices = vec![
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: Some(false),
                id: crate::camera_capture::native_camera_device_id("0x100000046d0825"),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: Some(false),
                id: crate::camera_capture::native_camera_device_id("0x14310000046d0825"),
                name: "USB Camera".to_string(),
                kind: DeviceKind::Camera,
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            },
        ];
        disambiguate_duplicate_camera_labels(&mut macos_devices);
        assert_eq!(macos_devices[0].name, "USB Camera (1) · USB 00-1");
        assert_eq!(macos_devices[1].name, "USB Camera (2) · USB 14-3.1");

        // Legacy avfoundation camera index lookup never guesses between twins.
        let av_twins = vec![
            AvFoundationDevice {
                uid_hex: None,
                index: 0,
                name: "USB Camera".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
            AvFoundationDevice {
                uid_hex: None,
                index: 1,
                name: "USB Camera".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
            AvFoundationDevice {
                uid_hex: None,
                index: 2,
                name: "FaceTime HD Camera".to_string(),
                kind: AvFoundationDeviceKind::Video,
            },
        ];
        assert_eq!(
            find_avfoundation_camera_index_in_devices(&av_twins, "USB Camera"),
            None
        );
        assert_eq!(
            find_avfoundation_camera_index_in_devices(&av_twins, "FaceTime HD Camera"),
            Some(2)
        );
    }
}

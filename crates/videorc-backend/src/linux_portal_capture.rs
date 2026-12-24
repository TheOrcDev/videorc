//! Linux screen capture through `org.freedesktop.portal.ScreenCast` (L4 of
//! `docs/linux-port-plan.md`, Plan 0006).
//!
//! The portal owns the picker UI: the app never enumerates monitors or
//! windows before consent. A source id therefore names a KIND of portal
//! source (`screen:portal:monitor`, `window:portal:window`), and the portal's
//! `restore_token` (persisted per source id beside the database) makes the
//! second and later starts silent. Source-id parsing stays available on
//! every platform so a stored portal id is recognized outside Linux. The
//! rest of the state model is compiled for tests on every platform
//! (`cfg(any(test, target_os = "linux"))`) and for Linux production; the
//! D-Bus session runner and the PipeWire reader live in
//! `linux_portal_session` / `linux_pipewire_stream` behind
//! `cfg(target_os = "linux")`.

#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(any(test, target_os = "linux"))]
use std::path::PathBuf;

#[cfg(any(test, target_os = "linux"))]
use serde::{Deserialize, Serialize};

#[cfg(any(test, target_os = "linux"))]
use crate::protocol::{Device, DeviceKind, DeviceStatus};
#[cfg(any(test, target_os = "linux"))]
use crate::source_status::SourceLifecycleStatus;

pub const PORTAL_MONITOR_SOURCE_ID: &str = "screen:portal:monitor";
pub const PORTAL_WINDOW_SOURCE_ID: &str = "window:portal:window";
#[cfg(target_os = "linux")]
const RESTORE_TOKENS_DIRECTORY_NAME: &str = "linux-portal";
#[cfg(any(test, target_os = "linux"))]
const RESTORE_TOKENS_FILE: &str = "restore-tokens.json";

/// Which portal source type the id asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSourceType {
    Monitor,
    Window,
}

pub fn parse_portal_source_id(id: &str) -> Option<PortalSourceType> {
    match id {
        PORTAL_MONITOR_SOURCE_ID => Some(PortalSourceType::Monitor),
        PORTAL_WINDOW_SOURCE_ID => Some(PortalSourceType::Window),
        _ => None,
    }
}

/// The states the port plan names for a portal-backed source. Every one
/// maps to a `SourceLifecycleStatus` the renderer already renders, so a
/// black frame always comes with its reason.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum PortalCaptureState {
    /// The portal dialog is up (or the restore token is being redeemed).
    ConsentPending,
    /// The user granted a stream; `node_id` is the PipeWire node to read.
    Granted {
        node_id: u32,
        restore_token: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
    },
    /// The user closed the picker without choosing.
    Cancelled,
    /// The compositor closed the session (screencast indicator, sleep, unplug).
    Revoked,
    /// The portal (or the compositor's backend) is not available at all.
    MissingSource { reason: String },
    /// The portal is there but did not answer in time: a share dialog it
    /// already shows (for Videorc or another app), or a wedged backend. An
    /// orphaned picker held xdg-desktop-portal-hyprland for every app and the
    /// copy said to install a portal (ogre, 2026-11-05).
    Unanswered { reason: String },
    /// The portal service went away (crashed or restarted) while its share
    /// dialog was open, so its answer will never come.
    PortalLost,
    /// A revoked session is being restarted with its restore token.
    Reconnecting,
}

#[cfg(any(test, target_os = "linux"))]
impl PortalCaptureState {
    pub fn lifecycle_status(&self) -> SourceLifecycleStatus {
        match self {
            PortalCaptureState::ConsentPending | PortalCaptureState::Reconnecting => {
                SourceLifecycleStatus::Starting
            }
            PortalCaptureState::Granted { .. } => SourceLifecycleStatus::Live,
            PortalCaptureState::Cancelled | PortalCaptureState::PortalLost => {
                SourceLifecycleStatus::PermissionNeeded
            }
            PortalCaptureState::Revoked
            | PortalCaptureState::MissingSource { .. }
            | PortalCaptureState::Unanswered { .. } => SourceLifecycleStatus::SourceMissing,
        }
    }

    /// Renderer-facing copy naming the real reason, never a silent black frame.
    pub fn message(&self) -> String {
        match self {
            PortalCaptureState::ConsentPending => {
                "Choose what to share in the desktop portal dialog.".to_string()
            }
            PortalCaptureState::Granted { .. } => {
                "Portal screen capture is live over PipeWire.".to_string()
            }
            PortalCaptureState::Cancelled => {
                "Screen sharing was cancelled in the desktop portal dialog; pick a source to try again.".to_string()
            }
            PortalCaptureState::PortalLost => {
                "The screen share dialog closed unexpectedly. Choose your screen again.".to_string()
            }
            PortalCaptureState::Revoked => {
                "The compositor ended the screen share; pick the source again to restart it.".to_string()
            }
            PortalCaptureState::MissingSource { reason } => format!(
                "Portal screen capture is unavailable: {reason} (needs xdg-desktop-portal with a compositor backend such as xdg-desktop-portal-hyprland, -wlr, -gnome or -kde, and PipeWire)."
            ),
            PortalCaptureState::Unanswered { reason } => format!(
                "The desktop's screen sharing service did not answer ({reason}). Close any open share dialog, then choose your screen again. If it keeps happening, restart xdg-desktop-portal or sign out and back in."
            ),
            PortalCaptureState::Reconnecting => {
                "Reconnecting the portal screen share with its saved token.".to_string()
            }
        }
    }
}

/// Persisted portal restore tokens, one per source id, so the picker only
/// shows on the first start of each source.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreTokens {
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
}

#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, Clone)]
pub struct RestoreTokenStore {
    directory: PathBuf,
}

#[cfg(any(test, target_os = "linux"))]
impl RestoreTokenStore {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Beside the database, like the VAAPI quarantine, so an isolated smoke
    /// never redeems or overwrites the owner's tokens.
    #[cfg(target_os = "linux")]
    pub fn default_directory() -> PathBuf {
        let database = crate::storage::default_database_path();
        database
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(RESTORE_TOKENS_DIRECTORY_NAME)
    }

    fn path(&self) -> PathBuf {
        self.directory.join(RESTORE_TOKENS_FILE)
    }

    pub fn load(&self) -> RestoreTokens {
        std::fs::read(self.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn token_for(&self, source_id: &str) -> Option<String> {
        self.load().tokens.get(source_id).cloned()
    }

    pub fn remember(&self, source_id: &str, token: Option<&str>) -> std::io::Result<()> {
        let mut tokens = self.load();
        match token {
            Some(token) if !token.is_empty() => {
                tokens
                    .tokens
                    .insert(source_id.to_string(), token.to_string());
            }
            _ => {
                tokens.tokens.remove(source_id);
            }
        }
        std::fs::create_dir_all(&self.directory)?;
        let json = serde_json::to_vec_pretty(&tokens).map_err(std::io::Error::other)?;
        let path = self.path();
        let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
        std::fs::write(&temp, &json)?;
        let result = crate::atomic_file::replace_file(&temp, &path);
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }

    /// A token the portal refused (revoked, or from another session) must be
    /// dropped so the next start shows the picker instead of failing forever.
    pub fn forget(&self, source_id: &str) -> std::io::Result<()> {
        self.remember(source_id, None)
    }
}

/// Whether this process can reach a desktop portal at all: a session bus
/// address and a Wayland or X11 display. The portal itself decides the rest
/// at start time (and reports it as `MissingSource`).
#[cfg(any(test, target_os = "linux"))]
pub fn portal_environment_available(env: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    let has_bus = env("DBUS_SESSION_BUS_ADDRESS").is_some_and(|value| !value.is_empty())
        || env("XDG_RUNTIME_DIR").is_some_and(|value| !value.is_empty());
    if !has_bus {
        return Err(
            "no D-Bus session bus (DBUS_SESSION_BUS_ADDRESS / XDG_RUNTIME_DIR unset)".to_string(),
        );
    }
    let has_display = env("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
        || env("DISPLAY").is_some_and(|value| !value.is_empty());
    if !has_display {
        return Err("no graphical session (WAYLAND_DISPLAY / DISPLAY unset)".to_string());
    }
    Ok(())
}

/// Whether the desktop portal can share the screen, from the session bus's
/// answers (`diagnostics.linuxDesktop`'s portal check): the frontend must run
/// or be startable, and expose ScreenCast. A bus that couldn't be asked
/// proves nothing, so it never marks the entries unavailable.
#[cfg(any(test, target_os = "linux"))]
pub fn portal_screen_cast_ready(
    portal: &crate::linux_desktop_check::LinuxPortalCheck,
) -> Result<(), String> {
    use crate::linux_desktop_check::BusServiceState;
    match portal.frontend {
        BusServiceState::Unknown => Ok(()),
        BusServiceState::Missing => Err(
            "no desktop portal is running on the session bus (org.freedesktop.portal.Desktop)"
                .to_string(),
        ),
        BusServiceState::Running | BusServiceState::Activatable => {
            if portal.screen_cast_version.is_some() || portal.detail.is_none() {
                Ok(())
            } else {
                Err("the desktop portal offers no screen sharing (no portal backend implements ScreenCast)".to_string())
            }
        }
    }
}

/// The two portal entries the Linux device list carries. The portal owns the
/// picker, so there is exactly one monitor entry and one window entry; their
/// availability reflects the session environment, not a monitor enumeration.
#[cfg(any(test, target_os = "linux"))]
pub fn portal_capture_devices(environment: Result<(), String>) -> Vec<Device> {
    let (status, detail) = match &environment {
        Ok(()) => (
            DeviceStatus::Available,
            "Desktop portal (xdg-desktop-portal + PipeWire): the compositor's picker chooses the exact source on first start.".to_string(),
        ),
        Err(reason) => (
            DeviceStatus::Unavailable,
            PortalCaptureState::MissingSource {
                reason: reason.clone(),
            }
            .message(),
        ),
    };
    vec![
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: PORTAL_MONITOR_SOURCE_ID.to_string(),
            name: "Screen (portal)".to_string(),
            kind: DeviceKind::Screen,
            status: status.clone(),
            detail: Some(detail.clone()),
            width: None,
            height: None,
        },
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: PORTAL_WINDOW_SOURCE_ID.to_string(),
            name: "Window (portal)".to_string(),
            kind: DeviceKind::Window,
            status,
            detail: Some(detail),
            width: None,
            height: None,
        },
    ]
}

/// PipeWire hands the app whichever of these it negotiated; the frame store
/// only speaks tightly packed BGRA, so every variant is converted on copy.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalPixelLayout {
    Bgrx,
    Bgra,
    Rgbx,
    Rgba,
}

/// Why a PipeWire buffer was not read. The producer (a desktop portal) fills
/// every field, so a wrong one drops that frame with its reason and is never
/// followed out of bounds.
#[cfg(any(test, target_os = "linux"))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // only the PipeWire stream names them all
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRefusal {
    NoChunk,
    Corrupted,
    Empty,
    NotMapped,
    NotReadable,
    FileTooShort,
    OffsetOutside,
    NegativeStride,
    StrideTooSmall,
    TooShort,
}

#[cfg(any(test, target_os = "linux"))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl FrameRefusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoChunk => "the buffer does not describe its data",
            Self::Corrupted => "the producer marked the frame as not to be read",
            Self::Empty => "the frame carries no picture data",
            Self::NotMapped => "the buffer's memory is not mapped (a GPU buffer, or none at all)",
            Self::NotReadable => "the buffer's memory is mapped without read access",
            Self::FileTooShort => "the buffer's file is shorter than the buffer claims",
            Self::OffsetOutside => "the picture starts outside the buffer",
            Self::NegativeStride => "the rows run backwards (negative stride)",
            Self::StrideTooSmall => "the rows are shorter than the picture is wide",
            Self::TooShort => "the data is too short for the picture's size",
        }
    }

    /// Producers send these in normal use: a cursor that moved over an
    /// unchanged screen, a frame the compositor did not finish.
    pub fn is_routine(self) -> bool {
        matches!(self, Self::Corrupted | Self::Empty)
    }
}

/// One buffer's `spa_chunk`, copied out once: the producer can rewrite the
/// original in shared memory at any time.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameChunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub corrupted: bool,
}

/// Where a `width`x`height` picture of four bytes a pixel lies in a buffer of
/// `buffer_len` bytes: the byte range its rows use, and its stride. A stride of
/// zero means tightly packed rows, and a size past the buffer's end stops there.
#[cfg(any(test, target_os = "linux"))]
pub fn frame_span(
    chunk: FrameChunk,
    buffer_len: usize,
    width: u32,
    height: u32,
) -> Result<(std::ops::Range<usize>, usize), FrameRefusal> {
    if chunk.corrupted {
        return Err(FrameRefusal::Corrupted);
    }
    if chunk.size == 0 || width == 0 || height == 0 {
        return Err(FrameRefusal::Empty);
    }
    let start = chunk.offset as usize;
    if start >= buffer_len {
        return Err(FrameRefusal::OffsetOutside);
    }
    let end = start.saturating_add(chunk.size as usize).min(buffer_len);
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or(FrameRefusal::TooShort)?;
    let stride = match usize::try_from(chunk.stride) {
        Err(_) => return Err(FrameRefusal::NegativeStride),
        Ok(0) => row_bytes,
        Ok(stride) if stride < row_bytes => return Err(FrameRefusal::StrideTooSmall),
        Ok(stride) => stride,
    };
    let needed = stride
        .checked_mul(height as usize - 1)
        .and_then(|rows| rows.checked_add(row_bytes))
        .ok_or(FrameRefusal::TooShort)?;
    if needed > end - start {
        return Err(FrameRefusal::TooShort);
    }
    Ok((start..start + needed, stride))
}

/// Copies one PipeWire video buffer (`stride` bytes per row, possibly padded)
/// into a tightly packed BGRA frame of `width`×`height`. Returns `false`
/// when the buffer is too short for the claimed geometry (the frame is
/// skipped, never published half-filled).
#[cfg(any(test, target_os = "linux"))]
pub fn copy_to_bgra(
    layout: PortalPixelLayout,
    src: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    dst: &mut Vec<u8>,
) -> bool {
    let row_bytes = width * 4;
    if stride < row_bytes || src.len() < stride * height.saturating_sub(1) + row_bytes {
        return false;
    }
    dst.resize(row_bytes * height, 0);
    for row in 0..height {
        let src_row = &src[row * stride..row * stride + row_bytes];
        let dst_row = &mut dst[row * row_bytes..(row + 1) * row_bytes];
        match layout {
            PortalPixelLayout::Bgra => dst_row.copy_from_slice(src_row),
            PortalPixelLayout::Bgrx => {
                for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    d.copy_from_slice(&[s[0], s[1], s[2], 0xff]);
                }
            }
            PortalPixelLayout::Rgbx | PortalPixelLayout::Rgba => {
                let has_alpha = layout == PortalPixelLayout::Rgba;
                for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    let alpha = if has_alpha { s[3] } else { 0xff };
                    d.copy_from_slice(&[s[2], s[1], s[0], alpha]);
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_ids_name_a_source_kind_not_a_monitor() {
        assert_eq!(
            parse_portal_source_id("screen:portal:monitor"),
            Some(PortalSourceType::Monitor)
        );
        assert_eq!(
            parse_portal_source_id("window:portal:window"),
            Some(PortalSourceType::Window)
        );
        assert_eq!(parse_portal_source_id("screen:portal:0"), None);
        assert_eq!(parse_portal_source_id("screen:screencapturekit:1"), None);
    }

    #[test]
    fn every_portal_state_maps_to_a_named_lifecycle_status() {
        assert_eq!(
            PortalCaptureState::ConsentPending.lifecycle_status(),
            SourceLifecycleStatus::Starting
        );
        assert_eq!(
            PortalCaptureState::Reconnecting.lifecycle_status(),
            SourceLifecycleStatus::Starting
        );
        assert_eq!(
            PortalCaptureState::Granted {
                node_id: 7,
                restore_token: None,
                width: None,
                height: None
            }
            .lifecycle_status(),
            SourceLifecycleStatus::Live
        );
        assert_eq!(
            PortalCaptureState::Cancelled.lifecycle_status(),
            SourceLifecycleStatus::PermissionNeeded
        );
        // A portal that went away mid-dialog asks the person again; it is not
        // a missing source (that would also forget a saved restore token).
        assert_eq!(
            PortalCaptureState::PortalLost.lifecycle_status(),
            SourceLifecycleStatus::PermissionNeeded
        );
        assert!(
            PortalCaptureState::PortalLost
                .message()
                .contains("Choose your screen again")
        );
        assert_eq!(
            PortalCaptureState::Revoked.lifecycle_status(),
            SourceLifecycleStatus::SourceMissing
        );
        let missing = PortalCaptureState::MissingSource {
            reason: "no portal".to_string(),
        };
        assert_eq!(
            missing.lifecycle_status(),
            SourceLifecycleStatus::SourceMissing
        );
        assert!(missing.message().contains("xdg-desktop-portal"));
        assert!(missing.message().contains("no portal"));
        // A portal that is there but busy must not tell the person to
        // install one.
        let unanswered = PortalCaptureState::Unanswered {
            reason: "CreateSession did not answer within 10s".to_string(),
        };
        assert_eq!(
            unanswered.lifecycle_status(),
            SourceLifecycleStatus::SourceMissing
        );
        assert!(unanswered.message().contains("did not answer"));
        assert!(unanswered.message().contains("Close any open share dialog"));
        assert!(!unanswered.message().contains("needs xdg-desktop-portal"));
        assert!(!unanswered.message().contains('\u{2014}'));
        assert!(
            PortalCaptureState::Cancelled
                .message()
                .contains("cancelled")
        );
    }

    #[test]
    fn restore_tokens_persist_per_source_and_forget_on_refusal() {
        let directory =
            std::env::temp_dir().join(format!("videorc-portal-tokens-{}", uuid::Uuid::new_v4()));
        let store = RestoreTokenStore::new(directory.clone());
        assert_eq!(store.token_for(PORTAL_MONITOR_SOURCE_ID), None);
        store
            .remember(PORTAL_MONITOR_SOURCE_ID, Some("tok-1"))
            .expect("remember");
        store
            .remember(PORTAL_WINDOW_SOURCE_ID, Some("tok-2"))
            .expect("remember");
        assert_eq!(
            store.token_for(PORTAL_MONITOR_SOURCE_ID).as_deref(),
            Some("tok-1")
        );
        assert_eq!(
            store.token_for(PORTAL_WINDOW_SOURCE_ID).as_deref(),
            Some("tok-2")
        );
        store.forget(PORTAL_MONITOR_SOURCE_ID).expect("forget");
        assert_eq!(store.token_for(PORTAL_MONITOR_SOURCE_ID), None);
        assert_eq!(
            store.token_for(PORTAL_WINDOW_SOURCE_ID).as_deref(),
            Some("tok-2")
        );
        // An empty token is a removal, not a stored empty string.
        store
            .remember(PORTAL_WINDOW_SOURCE_ID, Some(""))
            .expect("remember");
        assert_eq!(store.token_for(PORTAL_WINDOW_SOURCE_ID), None);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn portal_devices_report_the_environment_gap_instead_of_a_silent_black_frame() {
        let available = portal_capture_devices(Ok(()));
        assert_eq!(available.len(), 2);
        assert!(
            available
                .iter()
                .all(|device| device.status == DeviceStatus::Available)
        );
        assert_eq!(available[0].id, PORTAL_MONITOR_SOURCE_ID);
        assert_eq!(available[0].kind, DeviceKind::Screen);
        assert_eq!(available[1].id, PORTAL_WINDOW_SOURCE_ID);
        assert_eq!(available[1].kind, DeviceKind::Window);

        let missing = portal_capture_devices(Err("no graphical session".to_string()));
        assert!(
            missing
                .iter()
                .all(|device| device.status == DeviceStatus::Unavailable)
        );
        assert!(
            missing[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("no graphical session"))
        );
    }

    #[test]
    fn the_portal_shares_the_screen_only_when_it_runs_with_screen_cast() {
        use crate::linux_desktop_check::{BusServiceState, LinuxPortalCheck};
        let check = |frontend, version: Option<u32>, detail: Option<&str>| LinuxPortalCheck {
            frontend,
            screen_cast_version: version,
            backends: Vec::new(),
            detail: detail.map(str::to_string),
        };
        assert!(portal_screen_cast_ready(&check(BusServiceState::Running, Some(5), None)).is_ok());
        assert!(
            portal_screen_cast_ready(&check(BusServiceState::Activatable, Some(4), None)).is_ok()
        );
        // The bus couldn't be asked: no verdict, the entries stay available.
        assert!(
            portal_screen_cast_ready(&check(BusServiceState::Unknown, None, Some("bus"))).is_ok()
        );
        let missing = portal_screen_cast_ready(&check(BusServiceState::Missing, None, None))
            .expect_err("no frontend");
        assert!(
            missing.contains("no desktop portal is running"),
            "{missing}"
        );
        let no_cast = portal_screen_cast_ready(&check(
            BusServiceState::Running,
            None,
            Some("ScreenCast: no such interface"),
        ))
        .expect_err("no ScreenCast");
        assert!(no_cast.contains("no screen sharing"), "{no_cast}");
        // Either reason makes both entries unavailable, with the reason.
        let devices = portal_capture_devices(Err(missing));
        assert!(devices.iter().all(|d| {
            d.status == DeviceStatus::Unavailable
                && d.detail
                    .as_deref()
                    .is_some_and(|w| w.contains("no desktop portal is running"))
        }));
    }

    #[test]
    fn portal_environment_needs_a_bus_and_a_display() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |key: &str| -> Option<String> {
                vars.iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(portal_environment_available(&env(&[])).is_err());
        assert!(
            portal_environment_available(&env(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/x")]))
                .is_err()
        );
        assert!(
            portal_environment_available(&env(&[
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/x"),
                ("WAYLAND_DISPLAY", "wayland-1")
            ]))
            .is_ok()
        );
        assert!(
            portal_environment_available(&env(&[
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("DISPLAY", ":0")
            ]))
            .is_ok()
        );
    }

    fn chunk(offset: u32, size: u32, stride: i32) -> FrameChunk {
        FrameChunk {
            offset,
            size,
            stride,
            corrupted: false,
        }
    }

    #[test]
    fn frame_span_finds_a_normal_picture() {
        // 4x2, tightly packed, padded, offset, and with no stride given.
        assert_eq!(frame_span(chunk(0, 32, 16), 32, 4, 2), Ok((0..32, 16)));
        assert_eq!(frame_span(chunk(0, 48, 24), 48, 4, 2), Ok((0..40, 24)));
        assert_eq!(frame_span(chunk(8, 32, 16), 40, 4, 2), Ok((8..40, 16)));
        assert_eq!(frame_span(chunk(0, 32, 0), 32, 4, 2), Ok((0..32, 16)));
        // The last row's padding is never needed, so it may be missing.
        assert_eq!(frame_span(chunk(0, 40, 24), 40, 4, 2), Ok((0..40, 24)));
        // A size past the buffer's end stops at the buffer.
        assert_eq!(
            frame_span(chunk(0, u32::MAX, 16), 32, 4, 2),
            Ok((0..32, 16))
        );
    }

    #[test]
    fn frame_span_refuses_what_it_cannot_read_safely() {
        let refused = |chunk, len, width, height| frame_span(chunk, len, width, height).err();
        assert_eq!(
            refused(
                FrameChunk {
                    corrupted: true,
                    ..chunk(0, 32, 16)
                },
                32,
                4,
                2
            ),
            Some(FrameRefusal::Corrupted)
        );
        assert_eq!(
            refused(chunk(0, 0, 16), 32, 4, 2),
            Some(FrameRefusal::Empty)
        );
        assert_eq!(
            refused(chunk(0, 32, 16), 32, 0, 2),
            Some(FrameRefusal::Empty)
        );
        assert_eq!(
            refused(chunk(0, 32, 16), 32, 4, 0),
            Some(FrameRefusal::Empty)
        );
        assert_eq!(
            refused(chunk(32, 32, 16), 32, 4, 2),
            Some(FrameRefusal::OffsetOutside)
        );
        assert_eq!(
            refused(chunk(u32::MAX, u32::MAX, 16), 32, 4, 2),
            Some(FrameRefusal::OffsetOutside)
        );
        // Read as tight rows before, which showed a skewed picture.
        assert_eq!(
            refused(chunk(0, 32, -16), 32, 4, 2),
            Some(FrameRefusal::NegativeStride)
        );
        assert_eq!(
            refused(chunk(0, 32, i32::MIN), 32, 4, 2),
            Some(FrameRefusal::NegativeStride)
        );
        assert_eq!(
            refused(chunk(0, 32, 12), 32, 4, 2),
            Some(FrameRefusal::StrideTooSmall)
        );
        // An offset that leaves too little, and a size that says too little.
        assert_eq!(
            refused(chunk(4, 32, 16), 32, 4, 2),
            Some(FrameRefusal::TooShort)
        );
        assert_eq!(
            refused(chunk(0, 9, 16), 32, 4, 2),
            Some(FrameRefusal::TooShort)
        );
        // The stream grew and this buffer is still the old size.
        assert_eq!(
            refused(chunk(0, 32, 0), 32, 8, 4),
            Some(FrameRefusal::TooShort)
        );
        // A size whose byte count does not fit a usize.
        assert_eq!(
            refused(chunk(0, 32, 0), 32, u32::MAX, u32::MAX),
            Some(FrameRefusal::TooShort)
        );
    }

    #[test]
    fn copy_to_bgra_handles_padding_and_channel_order() {
        // 2x2, stride 12 (4 bytes of padding per row).
        let mut src = vec![0u8; 12 * 2];
        let px = |r: u8, g: u8, b: u8, a: u8| [r, g, b, a];
        src[0..4].copy_from_slice(&px(1, 2, 3, 9));
        src[4..8].copy_from_slice(&px(4, 5, 6, 9));
        src[12..16].copy_from_slice(&px(7, 8, 9, 9));
        src[16..20].copy_from_slice(&px(10, 11, 12, 9));
        let mut dst = Vec::new();
        assert!(copy_to_bgra(
            PortalPixelLayout::Rgbx,
            &src,
            12,
            2,
            2,
            &mut dst
        ));
        assert_eq!(
            dst,
            vec![3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
        assert!(copy_to_bgra(
            PortalPixelLayout::Rgba,
            &src,
            12,
            2,
            2,
            &mut dst
        ));
        assert_eq!(&dst[0..4], &[3, 2, 1, 9]);
        assert!(copy_to_bgra(
            PortalPixelLayout::Bgrx,
            &src,
            12,
            2,
            2,
            &mut dst
        ));
        assert_eq!(
            dst,
            [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
        );
        assert!(copy_to_bgra(
            PortalPixelLayout::Bgra,
            &src,
            12,
            2,
            2,
            &mut dst
        ));
        assert_eq!(&dst[12..16], &[10, 11, 12, 9]);
        // Too short for the claimed geometry: skipped, never half-filled.
        assert!(!copy_to_bgra(
            PortalPixelLayout::Bgra,
            &src[..20],
            12,
            2,
            3,
            &mut dst
        ));
        assert!(!copy_to_bgra(
            PortalPixelLayout::Bgra,
            &src,
            4,
            2,
            2,
            &mut dst
        ));
    }
}

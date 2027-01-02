//! Which monitor a Windows screen ID means.
//!
//! A screen is remembered by the monitor itself, never by where Windows lists
//! it. DXGI numbers a graphics adapter's outputs in order, so unplugging or
//! reordering monitors gives a monitor's number to another one; an ID made of
//! that number then captures a screen nobody chose. The ID holds a digest of
//! two things Windows says about the monitor:
//!
//! - its device path (`\\?\DISPLAY#<model>#<instance>#{…}`), which names the
//!   monitor on its connector and survives a restart, sleep and a re-plug into
//!   the same connector. Two identical monitors have two paths;
//! - its EDID serial fields, so a second monitor of the same model on the same
//!   connector is not taken for the first.
//!
//! Every open looks the ID up again. A monitor that is not attached is not
//! found, and no caller may put another one in its place.

// The rules are pure and tested everywhere; only Windows asks for displays.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::fmt;

use sha2::{Digest, Sha256};

const SCREEN_PREFIX: &str = "screen:dxgi:";
const MONITOR_MARK: &str = "monitor:";
const KEY_BYTES: usize = 16;
const DEFAULT_MONITOR_MODEL: &str = "Default_Monitor";
const BASIC_DISPLAY_PARENT_PREFIX: &str = r"ROOT\BasicDisplay\";

/// The digest of one monitor's identity. It says nothing about the monitor
/// (no serial number or model) in a log or a support bundle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowsMonitorKey([u8; KEY_BYTES]);

impl WindowsMonitorKey {
    pub(crate) fn new(device_path: &str, edid: Option<&[u8]>) -> Self {
        let mut digest = Sha256::new();
        digest.update(b"videorc-windows-monitor-v1\0");
        digest.update(device_path.trim().to_lowercase().as_bytes());
        digest.update(b"\0");
        if let Some(serial) = edid.and_then(edid_serial_fields) {
            digest.update(serial);
        }
        Self::from_digest(digest)
    }

    /// The one display of a computer whose display has no monitor identity
    /// (some virtual machines and remote sessions). It is found only while it
    /// is the one display attached, so it can never mean a second one.
    fn only_unidentified() -> Self {
        let mut digest = Sha256::new();
        digest.update(b"videorc-windows-only-unidentified-display-v1");
        Self::from_digest(digest)
    }

    fn from_digest(digest: Sha256) -> Self {
        let mut key = [0; KEY_BYTES];
        key.copy_from_slice(&digest.finalize()[..KEY_BYTES]);
        Self(key)
    }

    fn parse(text: &str) -> Option<Self> {
        if text.len() != KEY_BYTES * 2
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let mut key = [0; KEY_BYTES];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Self(key))
    }

    pub(crate) fn screen_id(self) -> String {
        format!("{SCREEN_PREFIX}{MONITOR_MARK}{self}")
    }
}

impl fmt::Display for WindowsMonitorKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for WindowsMonitorKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// The maker, model, serial number and serial text of an EDID block. The rest
/// of the block can change with the monitor's own settings (HDR, adaptive
/// sync), so it is no part of the identity.
fn edid_serial_fields(edid: &[u8]) -> Option<Vec<u8>> {
    const HEADER: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
    const SERIAL_TEXT: u8 = 0xff;
    if edid.len() < 128 || edid[..8] != HEADER {
        return None;
    }
    let mut fields = edid[8..16].to_vec();
    for descriptor in edid[54..126].as_chunks::<18>().0 {
        if descriptor[..3] == [0, 0, 0] && descriptor[3] == SERIAL_TEXT {
            fields.extend_from_slice(&descriptor[5..]);
        }
    }
    Some(fields)
}

/// `\\?\DISPLAY#<model>#<instance>#{…}` → `<model>\<instance>`, the monitor's
/// key under `Enum\DISPLAY`.
fn monitor_registry_instance(device_path: &str) -> Option<String> {
    let mut parts = device_path.split('#');
    let class = parts.next()?;
    let (model, instance) = (parts.next()?, parts.next()?);
    (class.to_ascii_uppercase().ends_with("DISPLAY") && !model.is_empty() && !instance.is_empty())
        .then(|| format!(r"{model}\{instance}"))
}

/// What a saved `screen:dxgi:` ID holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowsScreenId {
    Monitor(WindowsMonitorKey),
    /// Saved before 0.40.0: `screen:dxgi:<adapter LUID>:<output number>`. The
    /// numbers are dropped on purpose. Neither belongs to a monitor (Windows
    /// deals out adapter LUIDs again at every start), so nothing may open one.
    OldPosition,
}

impl WindowsScreenId {
    pub fn parse(id: &str) -> Option<Self> {
        let value = id.strip_prefix(SCREEN_PREFIX)?;
        if let Some(key) = value.strip_prefix(MONITOR_MARK) {
            return WindowsMonitorKey::parse(key).map(Self::Monitor);
        }
        let (adapter_luid, output_index) = value.rsplit_once(':')?;
        (adapter_luid.len() == 16
            && adapter_luid.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !output_index.is_empty()
            && output_index.bytes().all(|byte| byte.is_ascii_digit())
            && output_index.parse::<u32>().is_ok())
        .then_some(Self::OldPosition)
    }
}

/// One monitor showing one DXGI output, as attached right now. A mirrored
/// output has one entry for each of its monitors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachedDisplay {
    /// `None` when Windows names no monitor for the output.
    pub(crate) key: Option<WindowsMonitorKey>,
    pub(crate) adapter_index: u32,
    pub(crate) adapter_luid: u64,
    pub(crate) output_index: u32,
    /// GDI's name for the output (`\\.\DISPLAY1`): a position, only good for
    /// telling whether an adapter's output is this display's.
    pub(crate) gdi_name: String,
    /// The output's `HMONITOR`.
    pub(crate) monitor: isize,
    /// Where the monitor's top left corner is on the desktop.
    pub(crate) place: Option<(i32, i32)>,
    pub(crate) friendly_name: Option<String>,
    pub(crate) adapter_name: Option<String>,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
}

impl AttachedDisplay {
    fn still_held_by(&self, opened_by: OpenedBy, now: &Self) -> bool {
        self.key == now.key
            && self.adapter_luid == now.adapter_luid
            && self.place.is_some()
            && self.place == now.place
            && match opened_by {
                OpenedBy::Monitor => self.monitor == now.monitor,
                OpenedBy::OutputNumber => self.output_index == now.output_index,
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenLookupError {
    /// The chosen monitor is not attached.
    NotAttached,
    /// An ID from before 0.40.0 that more than one monitor could mean.
    PickAgain,
    /// Windows gave no usable answer: a display change is under way.
    Unreadable,
}

impl fmt::Display for ScreenLookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotAttached => "the chosen monitor is not attached",
            Self::PickAgain => "the saved screen names a position, not a monitor",
            Self::Unreadable => "Windows did not list its displays",
        })
    }
}

/// One monitor entry remembered under `Enum\DISPLAY\<model>\<instance>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RememberedMonitor {
    pub(crate) model: String,
    pub(crate) instance: String,
    /// Whether Windows PnP reports the device as currently present.
    /// `None` when presence could not be read.
    pub(crate) present: Option<bool>,
    /// `DEVPKEY_Device_Parent`, when read.
    pub(crate) parent: Option<String>,
}

impl RememberedMonitor {
    fn registry_instance(&self) -> String {
        format!(r"{}\{}", self.model, self.instance)
    }

    /// True only for Windows' leftover no-EDID Basic Display placeholder:
    /// model `Default_Monitor`, not attached now, not present in PnP, and
    /// parent under `ROOT\BasicDisplay\`. Any other entry — including an
    /// attached `Default_Monitor`, a real non-EDID monitor under a GPU, or an
    /// entry whose presence or parent could not be read — still counts.
    fn is_unattached_basic_display_placeholder(&self, attached_instances: &[String]) -> bool {
        self.model.eq_ignore_ascii_case(DEFAULT_MONITOR_MODEL)
            && !attached_instances
                .iter()
                .any(|attached| attached.eq_ignore_ascii_case(&self.registry_instance()))
            && self.present == Some(false)
            && self.parent.as_deref().is_some_and(is_basic_display_parent)
    }
}

fn is_basic_display_parent(parent: &str) -> bool {
    let trimmed = parent.trim();
    trimmed.len() > BASIC_DISPLAY_PARENT_PREFIX.len()
        && trimmed
            .get(..BASIC_DISPLAY_PARENT_PREFIX.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(BASIC_DISPLAY_PARENT_PREFIX))
}

/// How many monitors Windows remembers on this computer, leaving out only
/// unattached, non-present `Default_Monitor` placeholders under
/// `ROOT\BasicDisplay\`.
///
/// Returns `None` when any currently attached display is not represented among
/// the counted `Enum\DISPLAY` entries (including an empty or placeholder-only
/// registry, or a display with no `DISPLAY` registry instance), so Videorc
/// treats the count as unknown and asks instead of guessing.
pub(crate) fn count_remembered_monitors(
    entries: &[RememberedMonitor],
    attached_instances: &[Option<String>],
) -> Option<usize> {
    let attached_known: Vec<String> = attached_instances.iter().flatten().cloned().collect();
    let counted: Vec<String> = entries
        .iter()
        .filter(|entry| !entry.is_unattached_basic_display_placeholder(&attached_known))
        .map(RememberedMonitor::registry_instance)
        .collect();
    let all_attached_accounted_for = attached_instances.iter().all(|attached| {
        attached.as_deref().is_some_and(|instance| {
            counted
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(instance))
        })
    });
    all_attached_accounted_for.then_some(counted.len())
}

/// The displays attached at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DisplaySnapshot {
    pub(crate) displays: Vec<AttachedDisplay>,
    /// How many monitors Windows remembers ever having on this computer.
    /// `None` when it could not be counted.
    pub(crate) remembered_monitors: Option<usize>,
}

impl DisplaySnapshot {
    /// The attached display `id` means, or why there is none. Never a guess.
    pub(crate) fn find(&self, id: WindowsScreenId) -> Result<&AttachedDisplay, ScreenLookupError> {
        match id {
            WindowsScreenId::Monitor(key) => {
                let mut matches = self
                    .displays
                    .iter()
                    .filter(|display| self.key_of(display) == Some(key));
                match (matches.next(), matches.next()) {
                    (Some(display), None) => Ok(display),
                    // Two monitors Windows cannot tell apart are neither.
                    _ => Err(ScreenLookupError::NotAttached),
                }
            }
            WindowsScreenId::OldPosition => self
                .only_known_display()
                .ok_or(ScreenLookupError::PickAgain),
        }
    }

    /// The key a display is listed under; `None` leaves it off the list.
    pub(crate) fn key_of(&self, display: &AttachedDisplay) -> Option<WindowsMonitorKey> {
        display
            .key
            .or_else(|| (self.displays.len() == 1).then(WindowsMonitorKey::only_unidentified))
    }

    /// The display every ID from before 0.40.0 must mean: the only one
    /// attached, on a computer Windows never saw another monitor on. With a
    /// second monitor now or in the past, the old position could be either.
    pub(crate) fn only_known_display(&self) -> Option<&AttachedDisplay> {
        match self.displays.as_slice() {
            [only] if only.key.is_some() && self.remembered_monitors == Some(1) => Some(only),
            _ => None,
        }
    }

    /// The names a screen picker shows, one for each display: the monitor's
    /// own name, numbered when two share it, or `Display N` without one.
    pub(crate) fn picker_names(&self) -> Vec<String> {
        let names: Vec<Option<&str>> = self
            .displays
            .iter()
            .map(|display| {
                display
                    .friendly_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
            })
            .collect();
        names
            .iter()
            .enumerate()
            .map(|(index, name)| match name {
                None => format!("Display {}", index + 1),
                Some(name) => {
                    let twins = names.iter().filter(|other| *other == &Some(*name)).count();
                    if twins == 1 {
                        (*name).to_string()
                    } else {
                        let before = names[..index]
                            .iter()
                            .filter(|other| *other == &Some(*name))
                            .count();
                        format!("{name} ({})", before + 1)
                    }
                }
            })
            .collect()
    }
}

/// The FFmpeg `ddagrab=output_idx=<n>` number of the chosen monitor. Without a
/// device filter `ddagrab` opens the first adapter, so a monitor on another
/// one has no number there.
pub(crate) fn ddagrab_output_index(
    snapshot: &DisplaySnapshot,
    id: WindowsScreenId,
) -> Result<u32, DdagrabOutputError> {
    let display = snapshot.find(id).map_err(DdagrabOutputError::Lookup)?;
    if display.adapter_index != 0 {
        return Err(DdagrabOutputError::NonDefaultAdapter);
    }
    Ok(display.output_index)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DdagrabOutputError {
    Lookup(ScreenLookupError),
    NonDefaultAdapter,
}

impl DdagrabOutputError {
    /// What the user reads. A monitor on another card is there: only FFmpeg
    /// can't reach it, so "can't find it" would send them looking for a cable.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Lookup(_) => crate::recording::CHOSEN_SCREEN_NOT_FOUND_MESSAGE,
            Self::NonDefaultAdapter => SCREEN_ON_ANOTHER_CARD_MESSAGE,
        }
    }
}

pub(crate) const SCREEN_ON_ANOTHER_CARD_MESSAGE: &str = "Videorc can't capture this screen right now, because it's connected to your computer's second graphics card. Restart Videorc and try again, or pick another screen in Sources.";

/// What a capture opened its output with, and so what a display change can
/// hand to another monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenedBy {
    /// The monitor's handle: another monitor joining or leaving is no matter.
    Monitor,
    /// FFmpeg's `ddagrab` number, which moves with every such change.
    OutputNumber,
}

/// What a running capture does with the next picture after a display change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureHold {
    /// The capture still holds the chosen monitor's output.
    Publish,
    /// The chosen monitor is on another output or at another place on the
    /// desktop, or Windows can't say where it is right now. Windows moves the desktop before it moves the windows,
    /// so for a moment the monitor's new place still holds what another
    /// monitor showed there; and a running capture can go silent without an
    /// error. Publish nothing more: only a new capture, opened once the
    /// displays stand still, shows the chosen monitor again (W141).
    Moved,
    /// The chosen monitor is not here: stop this capture.
    Stop(ScreenLookupError),
}

/// How long the displays must stand still before a capture opens after a
/// change. Making a second monitor the main one took 0.8 s in a virtual
/// machine until both desktops were drawn.
pub(crate) const STAND_STILL: std::time::Duration = std::time::Duration::from_millis(1500);

/// Says when the displays have been the same for [`STAND_STILL`].
pub(crate) struct StandStill<T> {
    since: std::time::Instant,
    last: Option<T>,
}

impl<T: Clone + PartialEq> StandStill<T> {
    /// `changed_at` is the last change known of.
    pub(crate) fn new(changed_at: std::time::Instant) -> Self {
        Self {
            since: changed_at,
            last: None,
        }
    }

    pub(crate) fn observe(&mut self, displays: &T, at: std::time::Instant) -> bool {
        if self.last.as_ref().is_some_and(|last| last != displays) {
            self.since = at;
        }
        self.last = Some(displays.clone());
        at.saturating_duration_since(self.since) >= STAND_STILL
    }
}

pub(crate) fn capture_hold(
    bound: &AttachedDisplay,
    opened_by: OpenedBy,
    now: Result<&AttachedDisplay, ScreenLookupError>,
) -> CaptureHold {
    match now {
        Ok(display) if bound.still_held_by(opened_by, display) => CaptureHold::Publish,
        Ok(_) | Err(ScreenLookupError::Unreadable) => CaptureHold::Moved,
        Err(error) => CaptureHold::Stop(error),
    }
}

#[cfg(target_os = "windows")]
pub(crate) use platform::{
    ScreenWatch, ddagrab_display, displays_are_changing, lookup, note_display_change, snapshot,
    wait_until_still,
};

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_LOCATE_DEVNODE_PHANTOM,
        CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_NO_SUCH_DEVNODE, CR_SUCCESS,
    };
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
        QueryDisplayConfig,
    };
    use windows::Win32::Devices::Properties::{
        DEVPKEY_Device_IsPresent, DEVPKEY_Device_Parent, DEVPROP_FALSE, DEVPROP_TYPE_BOOLEAN,
        DEVPROP_TYPE_STRING, DEVPROPTYPE,
    };
    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
        ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, LPARAM, RECT,
    };
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIFactory1};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
        GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_READ, RRF_RT_REG_BINARY, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

    use super::*;
    use crate::screen_capture::{utf16_z, windows_dxgi_output_native_dimensions};

    /// One listing, its topology read again, is retried this often before a
    /// display change under way makes it [`ScreenLookupError::Unreadable`].
    const SNAPSHOT_ATTEMPTS: usize = 3;
    /// `EnumDisplayDevicesW` answers with the device interface path.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    const MONITOR_CLASS_ROOT: &str = r"SYSTEM\CurrentControlSet\Enum\DISPLAY";

    /// A monitor on one GDI output, as the display configuration names it.
    #[derive(Clone, PartialEq, Eq)]
    struct ConfiguredMonitor {
        gdi_name: String,
        device_path: String,
        friendly_name: Option<String>,
    }

    /// The attached display `id` means right now.
    pub(crate) fn lookup(id: WindowsScreenId) -> Result<AttachedDisplay, ScreenLookupError> {
        let (mut snapshot, attached_instances) = attached_displays()?;
        if id == WindowsScreenId::OldPosition {
            snapshot.remembered_monitors = remembered_monitors(&attached_instances);
        }
        snapshot.find(id).cloned()
    }

    /// Every attached display, for the screen list.
    pub(crate) fn snapshot() -> Result<DisplaySnapshot, ScreenLookupError> {
        let (mut snapshot, attached_instances) = attached_displays()?;
        snapshot.remembered_monitors = remembered_monitors(&attached_instances);
        Ok(snapshot)
    }

    /// The chosen monitor's display when FFmpeg's `ddagrab` can open it.
    pub(crate) fn ddagrab_display(
        id: WindowsScreenId,
    ) -> Result<AttachedDisplay, DdagrabOutputError> {
        let snapshot = snapshot().map_err(DdagrabOutputError::Lookup)?;
        ddagrab_output_index(&snapshot, id)?;
        snapshot
            .find(id)
            .cloned()
            .map_err(DdagrabOutputError::Lookup)
    }

    /// DXGI's outputs joined with their monitors. The configuration is read
    /// before and after DXGI, so a display change between the two never pairs
    /// one monitor's identity with another one's output.
    fn attached_displays() -> Result<(DisplaySnapshot, Vec<Option<String>>), ScreenLookupError> {
        for _ in 0..SNAPSHOT_ATTEMPTS {
            let before = configured_monitors();
            let Ok(displays) = dxgi_displays(&before) else {
                continue;
            };
            if configured_monitors() == before {
                let (displays, instances): (Vec<_>, Vec<_>) = displays.into_iter().unzip();
                return Ok((
                    DisplaySnapshot {
                        displays,
                        remembered_monitors: None,
                    },
                    instances,
                ));
            }
        }
        Err(ScreenLookupError::Unreadable)
    }

    fn dxgi_displays(
        monitors: &[ConfiguredMonitor],
    ) -> windows::core::Result<Vec<(AttachedDisplay, Option<String>)>> {
        // SAFETY: DXGI hands back owned COM interfaces and plain descriptors.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut displays = Vec::new();
        for adapter_index in 0.. {
            let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            let adapter_desc = unsafe { adapter.GetDesc1()? };
            let luid = adapter_desc.AdapterLuid;
            for output_index in 0.. {
                let output = match unsafe { adapter.EnumOutputs(output_index) } {
                    Ok(output) => output,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(error) => return Err(error),
                };
                let output_desc = unsafe { output.GetDesc()? };
                if !output_desc.AttachedToDesktop.as_bool() || output_desc.Monitor.is_invalid() {
                    continue;
                }
                let gdi_name = utf16_z(&output_desc.DeviceName).unwrap_or_default();
                let (width, height) = windows_dxgi_output_native_dimensions(&output_desc);
                let display = AttachedDisplay {
                    key: None,
                    adapter_index,
                    adapter_luid: (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart),
                    output_index,
                    gdi_name: gdi_name.clone(),
                    monitor: output_desc.Monitor.0 as isize,
                    place: desktop_place(output_desc.Monitor.0 as isize),
                    friendly_name: None,
                    adapter_name: utf16_z(&adapter_desc.Description),
                    width,
                    height,
                };
                let shown: Vec<_> = monitors
                    .iter()
                    .filter(|monitor| monitor.gdi_name.eq_ignore_ascii_case(&gdi_name))
                    .collect();
                if shown.is_empty() {
                    displays.push((display, None));
                    continue;
                }
                for monitor in shown {
                    displays.push((
                        AttachedDisplay {
                            key: monitor_key(&monitor.device_path),
                            friendly_name: monitor.friendly_name.clone(),
                            ..display.clone()
                        },
                        monitor_registry_instance(&monitor.device_path),
                    ));
                }
            }
        }
        Ok(displays)
    }

    /// Read for every picture; `None` when the handle names no monitor now.
    fn desktop_place(monitor: isize) -> Option<(i32, i32)> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a query by value; a stale handle is refused by Windows.
        unsafe { GetMonitorInfoW(HMONITOR(monitor as *mut _), &mut info) }
            .as_bool()
            .then_some((info.rcMonitor.left, info.rcMonitor.top))
    }

    /// Every monitor's handle and rectangle on the desktop.
    fn desktop_layout() -> Vec<(isize, [i32; 4])> {
        unsafe extern "system" fn add(
            monitor: HMONITOR,
            _: HDC,
            rect: *mut RECT,
            layout: LPARAM,
        ) -> BOOL {
            // SAFETY: `layout` is the vector below, alive for the whole call,
            // and Windows hands over a valid rectangle.
            let (layout, rect) =
                unsafe { (&mut *(layout.0 as *mut Vec<(isize, [i32; 4])>), &*rect) };
            layout.push((
                monitor.0 as isize,
                [rect.left, rect.top, rect.right, rect.bottom],
            ));
            BOOL::from(true)
        }

        let mut layout: Vec<(isize, [i32; 4])> = Vec::new();
        // SAFETY: the callback runs only during this call.
        let _ =
            unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut layout as isize)) };
        // Windows promises no order.
        layout.sort_unstable();
        layout
    }

    static LAST_DISPLAY_CHANGE: Mutex<Option<Instant>> = Mutex::new(None);

    /// Windows, or a capture on its own, noticed that the displays change.
    pub(crate) fn note_display_change() {
        *LAST_DISPLAY_CHANGE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
    }

    fn last_display_change() -> Option<Instant> {
        *LAST_DISPLAY_CHANGE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A display change was noticed less than [`STAND_STILL`] ago.
    pub(crate) fn displays_are_changing() -> bool {
        last_display_change().is_some_and(|at| at.elapsed() < STAND_STILL)
    }

    /// Waits until a display change noticed a moment ago is over; at once when
    /// there was none. `false` when `given_up` ended the wait.
    pub(crate) fn wait_until_still(mut given_up: impl FnMut() -> bool) -> bool {
        let Some(changed_at) = last_display_change().filter(|at| at.elapsed() < STAND_STILL) else {
            return true;
        };
        let mut still = StandStill::new(changed_at);
        loop {
            if given_up() {
                return false;
            }
            let seen = (
                crate::device_watch::topology_generation(),
                last_display_change(),
                desktop_layout(),
            );
            if still.observe(&seen, Instant::now()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `None` when Windows holds a serial it will not hand over: a key
    /// without it would be another monitor's.
    fn monitor_key(device_path: &str) -> Option<WindowsMonitorKey> {
        let edid = monitor_edid(device_path).ok()?;
        Some(WindowsMonitorKey::new(device_path, edid.as_deref()))
    }

    /// The active monitors. The display configuration has no answer in some
    /// remote sessions; GDI then names the same device paths.
    fn configured_monitors() -> Vec<ConfiguredMonitor> {
        let monitors = display_config_monitors().unwrap_or_default();
        if monitors.is_empty() {
            gdi_monitors()
        } else {
            monitors
        }
    }

    fn display_config_monitors() -> Option<Vec<ConfiguredMonitor>> {
        let paths = active_paths()?;
        let mut monitors = Vec::with_capacity(paths.len());
        for path in paths {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: each header is the first field of a packet of the size
            // it names, alive for the call.
            let named = unsafe {
                DisplayConfigGetDeviceInfo(&mut source.header) == 0
                    && DisplayConfigGetDeviceInfo(&mut target.header) == 0
            };
            if let (true, Some(gdi_name), Some(device_path)) = (
                named,
                utf16_z(&source.viewGdiDeviceName),
                utf16_z(&target.monitorDevicePath),
            ) {
                monitors.push(ConfiguredMonitor {
                    gdi_name,
                    device_path,
                    friendly_name: utf16_z(&target.monitorFriendlyDeviceName),
                });
            }
        }
        Some(monitors)
    }

    fn active_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
        for _ in 0..SNAPSHOT_ATTEMPTS {
            let (mut path_count, mut mode_count) = (0, 0);
            // SAFETY: both counts are local out parameters.
            let sized = unsafe {
                GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            };
            if sized != ERROR_SUCCESS {
                return None;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            // SAFETY: the arrays hold as many entries as the counts say.
            let read = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    paths.as_mut_ptr(),
                    &mut mode_count,
                    modes.as_mut_ptr(),
                    None,
                )
            };
            if read == ERROR_SUCCESS {
                paths.truncate(path_count as usize);
                return Some(paths);
            }
            // The displays changed between the two calls: size again.
            if read != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        None
    }

    fn gdi_monitors() -> Vec<ConfiguredMonitor> {
        let device = || DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let mut monitors = Vec::new();
        for output_index in 0.. {
            let mut output = device();
            // SAFETY: the structure is local and names its own size.
            if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), output_index, &mut output, 0) }
                .as_bool()
            {
                break;
            }
            let Some(gdi_name) = utf16_z(&output.DeviceName) else {
                continue;
            };
            for monitor_index in 0.. {
                let mut monitor = device();
                // SAFETY: as above; DeviceName is NUL-terminated by Windows.
                if !unsafe {
                    EnumDisplayDevicesW(
                        PCWSTR(output.DeviceName.as_ptr()),
                        monitor_index,
                        &mut monitor,
                        EDD_GET_DEVICE_INTERFACE_NAME,
                    )
                }
                .as_bool()
                {
                    break;
                }
                if monitor.StateFlags.contains(DISPLAY_DEVICE_ACTIVE)
                    && let Some(device_path) = utf16_z(&monitor.DeviceID)
                {
                    monitors.push(ConfiguredMonitor {
                        gdi_name: gdi_name.clone(),
                        device_path,
                        friendly_name: None,
                    });
                }
            }
        }
        monitors
    }

    /// The EDID Windows stored for the monitor. `Ok(None)` when it has none;
    /// an error when there may be one.
    fn monitor_edid(device_path: &str) -> Result<Option<Vec<u8>>, ()> {
        let Some(instance) = monitor_registry_instance(device_path) else {
            return Ok(None);
        };
        let key = HSTRING::from(format!(
            r"{MONITOR_CLASS_ROOT}\{instance}\Device Parameters"
        ));
        let mut block = vec![0_u8; 1024];
        let mut length = block.len() as u32;
        let read_block = |block: &mut Vec<u8>, length: &mut u32| {
            // SAFETY: the buffer is `length` bytes long and outlives the call.
            unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    &key,
                    w!("EDID"),
                    RRF_RT_REG_BINARY,
                    None,
                    Some(block.as_mut_ptr().cast()),
                    Some(length),
                )
            }
        };
        let mut read = read_block(&mut block, &mut length);
        if read == ERROR_MORE_DATA {
            // A long EDID; Windows said how long.
            block.resize(length as usize, 0);
            read = read_block(&mut block, &mut length);
        }
        if read == ERROR_SUCCESS {
            block.truncate(length as usize);
            Ok(Some(block))
        } else if read == ERROR_FILE_NOT_FOUND || read == ERROR_PATH_NOT_FOUND {
            Ok(None)
        } else {
            Err(())
        }
    }

    /// Every monitor Windows installed on this computer, attached or not,
    /// leaving out only unattached, non-present `Default_Monitor` placeholders
    /// under `ROOT\BasicDisplay\`.
    fn remembered_monitors(attached_instances: &[Option<String>]) -> Option<usize> {
        let attached_known: Vec<String> = attached_instances.iter().flatten().cloned().collect();
        let models = registry_subkeys(MONITOR_CLASS_ROOT)?;
        let mut entries = Vec::new();
        for model in models {
            let instances = registry_subkeys(&format!(r"{MONITOR_CLASS_ROOT}\{model}"))?;
            let is_default_model = model.eq_ignore_ascii_case(DEFAULT_MONITOR_MODEL);
            for instance in instances {
                let registry_instance = format!(r"{model}\{instance}");
                let attached = attached_known
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&registry_instance));
                // Only unattached `Default_Monitor` entries can ever be skipped;
                // avoid querying PnP for every other remembered monitor.
                let (present, parent) = if is_default_model && !attached {
                    pnp_monitor_presence_and_parent(&format!(r"DISPLAY\{registry_instance}"))
                } else {
                    (None, None)
                };
                entries.push(RememberedMonitor {
                    model: model.clone(),
                    instance,
                    present,
                    parent,
                });
            }
        }
        count_remembered_monitors(&entries, attached_instances)
    }

    /// Reads whether a remembered monitor is present in PnP and, when
    /// `CM_LOCATE_DEVNODE_NORMAL` reports it absent (`CR_NO_SUCH_DEVNODE`),
    /// reads its `DEVPKEY_Device_Parent` from the phantom devnode. If
    /// `DEVPKEY_Device_IsPresent` still says present, it reports `Some(true)`.
    /// Any unreadable locate or parent answer returns `None` so the caller
    /// counts the monitor rather than guessing.
    fn pnp_monitor_presence_and_parent(device_instance_id: &str) -> (Option<bool>, Option<String>) {
        let wide_id: Vec<u16> = device_instance_id.encode_utf16().chain(Some(0)).collect();
        let mut devinst: u32 = 0;
        // SAFETY: `devinst` is a local out parameter and `wide_id` is NUL-terminated.
        let live = unsafe {
            CM_Locate_DevNodeW(
                &raw mut devinst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if live == CR_SUCCESS {
            return (Some(true), None);
        }
        if live != CR_NO_SUCH_DEVNODE {
            return (None, None);
        }
        // SAFETY: same as above, querying the non-present (phantom) devnode.
        let phantom = unsafe {
            CM_Locate_DevNodeW(
                &raw mut devinst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_PHANTOM,
            )
        };
        if phantom != CR_SUCCESS {
            return (None, None);
        }
        if devnode_is_present(devinst) == Some(true) {
            return (Some(true), None);
        }
        let parent = devnode_string_property(devinst, &DEVPKEY_Device_Parent);
        (Some(false), parent)
    }

    fn devnode_is_present(devinst: u32) -> Option<bool> {
        let mut prop_type = DEVPROPTYPE(0);
        let mut value: u8 = 0;
        let mut size = std::mem::size_of::<u8>() as u32;
        // SAFETY: `value` is 1 byte, matching `size`.
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                &DEVPKEY_Device_IsPresent,
                &raw mut prop_type,
                Some(&raw mut value),
                &raw mut size,
                0,
            )
        };
        (cr == CR_SUCCESS && prop_type == DEVPROP_TYPE_BOOLEAN && size == 1)
            .then_some(value != DEVPROP_FALSE.0)
    }

    fn devnode_string_property(
        devinst: u32,
        key: &windows::Win32::Foundation::DEVPROPKEY,
    ) -> Option<String> {
        let mut prop_type = DEVPROPTYPE(0);
        let mut size: u32 = 0;
        // SAFETY: sizing query with `propertybuffer: None`.
        let sized = unsafe {
            CM_Get_DevNode_PropertyW(devinst, key, &raw mut prop_type, None, &raw mut size, 0)
        };
        if (sized != CR_BUFFER_SMALL && sized != CR_SUCCESS) || size < 2 || !size.is_multiple_of(2)
        {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: `buf` is `size` bytes long and outlives the call.
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                key,
                &raw mut prop_type,
                Some(buf.as_mut_ptr()),
                &raw mut size,
                0,
            )
        };
        if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING {
            return None;
        }
        let len = (size as usize).min(buf.len());
        let units: Vec<u16> = buf[..len]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        utf16_z(&units)
    }

    fn registry_subkeys(path: &str) -> Option<Vec<String>> {
        struct Key(HKEY);
        impl Drop for Key {
            fn drop(&mut self) {
                // SAFETY: opened below and closed once.
                let _ = unsafe { RegCloseKey(self.0) };
            }
        }

        let mut key = HKEY::default();
        // SAFETY: the path outlives the call and `key` is a local out handle.
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(path),
                None,
                KEY_READ | KEY_ENUMERATE_SUB_KEYS,
                &mut key,
            )
        };
        if opened != ERROR_SUCCESS {
            return None;
        }
        let key = Key(key);
        let mut names = Vec::new();
        for index in 0.. {
            // A registry key name is at most 255 characters.
            let mut name = [0_u16; 256];
            let mut length = name.len() as u32;
            // SAFETY: `name` holds `length` characters.
            let read = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if read == ERROR_NO_MORE_ITEMS {
                return Some(names);
            }
            if read != ERROR_SUCCESS {
                return None;
            }
            names.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        None
    }

    /// Keeps a running capture on its monitor. Asked before every picture is
    /// published; it looks the monitor up again only when Windows says its
    /// displays changed.
    pub(crate) struct ScreenWatch {
        id: WindowsScreenId,
        bound: AttachedDisplay,
        opened_by: OpenedBy,
        /// `None` asks again before the next picture.
        settled: Option<Settled>,
    }

    struct Settled {
        factory: IDXGIFactory1,
        generation: u64,
    }

    impl Settled {
        fn now() -> Option<Self> {
            let generation = crate::device_watch::topology_generation();
            // SAFETY: DXGI hands back an owned COM interface.
            unsafe { CreateDXGIFactory1() }.ok().map(|factory| Self {
                factory,
                generation,
            })
        }

        fn holds(&self) -> bool {
            self.generation == crate::device_watch::topology_generation()
                // SAFETY: a plain query on an owned interface.
                && unsafe { self.factory.IsCurrent() }.as_bool()
        }
    }

    impl ScreenWatch {
        /// `bound` is what the capture opened. The first question always asks
        /// Windows again, so a change while it opened is caught too.
        pub(crate) fn new(
            id: WindowsScreenId,
            bound: AttachedDisplay,
            opened_by: OpenedBy,
        ) -> Self {
            Self {
                id,
                bound,
                opened_by,
                settled: None,
            }
        }

        pub(crate) fn hold(&mut self) -> CaptureHold {
            // The place is asked for every time: a picture can arrive before
            // Windows tells anyone that the displays changed.
            if desktop_place(self.bound.monitor) == self.bound.place
                && self.settled.as_ref().is_some_and(Settled::holds)
            {
                return CaptureHold::Publish;
            }
            // Taken before the look-up: a change during it asks once more.
            let settled = Settled::now();
            let now = lookup(self.id);
            let hold = capture_hold(
                &self.bound,
                self.opened_by,
                now.as_ref().map_err(|error| *error),
            );
            if hold == CaptureHold::Publish {
                self.settled = settled;
            } else {
                self.settled = None;
                note_display_change();
            }
            hold
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Runs against the machine's own displays (Windows CI).
        #[test]
        fn the_displays_attached_here_are_found_by_their_own_ids() {
            let snapshot = snapshot().expect("Windows lists its displays");
            for display in &snapshot.displays {
                let Some(key) = snapshot.key_of(display) else {
                    continue;
                };
                let id = WindowsScreenId::parse(&key.screen_id()).expect("a listed ID parses");
                let found = lookup(id).expect("a listed display is found");
                for opened_by in [OpenedBy::Monitor, OpenedBy::OutputNumber] {
                    assert!(display.still_held_by(opened_by, &found));
                    let mut watch = ScreenWatch::new(id, found.clone(), opened_by);
                    assert_eq!(watch.hold(), CaptureHold::Publish);
                    // Asked again with nothing changed.
                    assert_eq!(watch.hold(), CaptureHold::Publish);
                }
            }
            let absent = WindowsMonitorKey::new("no such monitor", None);
            assert_eq!(
                lookup(WindowsScreenId::Monitor(absent)),
                Err(ScreenLookupError::NotAttached)
            );
        }
    }
}

#[cfg(test)]
#[path = "windows_displays_tests.rs"]
mod tests;

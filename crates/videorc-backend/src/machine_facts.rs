//! What the support bundle says about the computer itself (#3113).
//!
//! Four Iris Xe bundles could not say whether the laptop ran on its charger
//! or its battery, in which Windows power mode, at what CPU clock, or on
//! which GPU driver, while the same CPU-only check rung scored 30.0, 22.0 and
//! 11.5 fps on three sittings. A laptop's power state was the likeliest
//! cause and the one thing nobody could read. The bundle now carries it,
//! sampled when the bundle is made, and the performance check and every
//! session (a take, a stream, the Replay buffer) log one power line when
//! they start, since a bundle is often exported after the charger went back
//! in.
//!
//! Only the machine: never its name, the user's name, or a serial number.
//! Each fact that could not be read is named under `unread` rather than
//! guessed.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<MachineOs>,
    pub cpu: MachineCpu,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
    pub gpus: Vec<MachineGpu>,
    /// Windows' hardware-accelerated GPU scheduling (HAGS); `None` where the
    /// driver never set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardware_gpu_scheduling: Option<bool>,
    pub power: MachinePower,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineOs {
    pub name: String,
    /// The release, such as `24H2`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Build and update revision, such as `26100.2605`.
    pub build: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineCpu {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logical_cores: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineGpu {
    pub name: String,
    /// PCI vendor, such as `0x8086` (Intel).
    pub vendor_id: String,
    pub device_id: String,
    /// The user-mode driver version, as Device Manager shows it
    /// (`31.0.101.4502`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
    pub dedicated_video_memory_bytes: u64,
    pub shared_system_memory_bytes: u64,
    /// The LUID the logs name adapters by (`primaryEncoderAdapterLuid`).
    pub adapter_luid: String,
    pub outputs: Vec<MachineDisplay>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineDisplay {
    pub name: String,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_hz: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PowerSource {
    Charger,
    Battery,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachinePower {
    pub source: PowerSource,
    /// `None` without a battery (a desktop) or while Windows does not know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery_saver: Option<bool>,
    /// The Settings power mode slider for the current power source:
    /// `best-power-efficiency`, `balanced`, `better-performance` or
    /// `best-performance` (else the overlay's GUID).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_mode: Option<String>,
    /// The Control Panel power plan: one of Windows' own (`balanced`,
    /// `high-performance`, `power-saver`, `ultimate-performance`) or
    /// `custom`. Never its name, which a person or a company can write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_plan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_clock: Option<CpuClock>,
    /// The backend's own power throttling opt-out (`power_throttling.rs`).
    pub high_qos: String,
}

/// The CPU clock as Windows reports it, over all logical processors: the
/// mean current clock, the highest rated clock, and the tightest limit, as a
/// share of that processor's own rated clock (a hybrid CPU's efficient cores
/// are rated lower, so a limit in MHz would read as a cap on a desktop).
/// Under 100 is a power or heat cap.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CpuClock {
    pub current_mhz: u32,
    pub max_mhz: u32,
    pub limit_percent: u32,
}

/// Everything, for the support bundle. Blocking: run it off the runtime.
pub fn sample() -> MachineFacts {
    let mut facts = MachineFacts {
        power: sample_power(),
        ..MachineFacts::default()
    };
    #[cfg(target_os = "windows")]
    platform::fill(&mut facts);
    #[cfg(not(target_os = "windows"))]
    {
        facts.cpu.logical_cores = std::thread::available_parallelism()
            .ok()
            .and_then(|cores| u32::try_from(cores.get()).ok());
    }
    facts
}

/// Everything, or `None` once `limit` is over: a graphics driver that does
/// not answer costs the bundle this section, never the bundle (#3200).
/// While that read is still stuck, a later bundle goes without the section
/// at once: only one read ever holds a blocking thread.
pub async fn sample_within(limit: std::time::Duration) -> Option<MachineFacts> {
    static READING: AtomicBool = AtomicBool::new(false);
    within(limit, &READING, sample).await
}

/// Frees the read's place when the read itself ends, a panic included, and
/// never because its caller gave up.
struct Reading(&'static AtomicBool);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

async fn within<T: Send + 'static>(
    limit: std::time::Duration,
    reading: &'static AtomicBool,
    read: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if reading.swap(true, Ordering::AcqRel) {
        return None;
    }
    let place = Reading(reading);
    let read = move || {
        let _place = place;
        read()
    };
    tokio::time::timeout(limit, tokio::task::spawn_blocking(read))
        .await
        .ok()?
        .ok()
}

/// The power facts, on the same terms as [`sample_within`] and with a place
/// of their own. A read slower than `limit` is dropped: it would no longer
/// say what a session started on.
pub async fn sample_power_within(limit: std::time::Duration) -> Option<MachinePower> {
    static READING: AtomicBool = AtomicBool::new(false);
    within(limit, &READING, sample_power).await
}

/// The power facts alone: cheap enough for a log line at a session's start.
/// Blocking: run it off the runtime.
pub fn sample_power() -> MachinePower {
    let power = MachinePower {
        high_qos: crate::power_throttling::current_process_status(),
        ..MachinePower::default()
    };
    #[cfg(target_os = "windows")]
    let power = platform::with_power(power);
    power
}

/// One line for the backend log: the power facts a bundle exported later
/// can no longer read.
pub fn power_summary(context: &str, power: &MachinePower) -> String {
    let mut parts = vec![match (power.source, power.battery_percent) {
        (PowerSource::Charger, Some(percent)) => format!("on charger ({percent}%)"),
        (PowerSource::Charger, None) => "on charger".to_string(),
        (PowerSource::Battery, Some(percent)) => format!("on battery ({percent}%)"),
        (PowerSource::Battery, None) => "on battery".to_string(),
        (PowerSource::Unknown, _) => "power source unknown".to_string(),
    }];
    if let Some(saver) = power.battery_saver {
        parts.push(format!(
            "battery saver {}",
            if saver { "on" } else { "off" }
        ));
    }
    if let Some(mode) = &power.power_mode {
        parts.push(format!("power mode {mode}"));
    }
    if let Some(plan) = &power.power_plan {
        parts.push(format!("plan {plan}"));
    }
    if let Some(clock) = power.cpu_clock {
        parts.push(format!(
            "CPU {} of {} MHz (limit {}%)",
            clock.current_mhz, clock.max_mhz, clock.limit_percent
        ));
    }
    if !power.high_qos.is_empty() {
        parts.push(format!("high QoS {}", power.high_qos));
    }
    format!("Machine power at {context}: {}.", parts.join(", "))
}

/// The Settings power mode an overlay scheme GUID stands for.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn power_mode_name(overlay: u128) -> String {
    match overlay {
        0x961cc777_2547_4f9d_8174_7d86181b8a7a => "best-power-efficiency".to_string(),
        0 => "balanced".to_string(),
        0x3af9b8d9_7c97_431d_ad78_34a8bfea439f => "better-performance".to_string(),
        0xded574b5_45a0_4f42_8737_46345c09c238 => "best-performance".to_string(),
        other => {
            let hex = format!("{other:032x}");
            format!(
                "{}-{}-{}-{}-{}",
                &hex[0..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            )
        }
    }
}

/// Windows' own power plan a scheme GUID stands for; any other is `custom`,
/// so a name someone typed never leaves the computer.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn power_plan_name(scheme: u128) -> &'static str {
    match scheme {
        0x381b4222_f694_41f0_9685_ff5bb260df2e => "balanced",
        0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c => "high-performance",
        0xa1841308_3541_4fab_bc81_f71556f20b4a => "power-saver",
        0xe9a42b02_d5df_448d_aa00_03f14749eb61 => "ultimate-performance",
        _ => "custom",
    }
}

/// A DXGI user-mode driver version as Device Manager prints it.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn driver_version_text(version: u64) -> String {
    format!(
        "{}.{}.{}.{}",
        (version >> 48) & 0xffff,
        (version >> 32) & 0xffff,
        (version >> 16) & 0xffff,
        version & 0xffff
    )
}

/// `SYSTEM_POWER_STATUS` read as facts: the AC line, the battery flag (its 128
/// bit: no battery, or unknown at 255) and percent (255: unknown), and the status flag (1: battery
/// saver on).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn power_status_facts(
    ac_line: u8,
    battery_flag: u8,
    battery_percent: u8,
    status_flag: u8,
) -> (PowerSource, Option<u8>, Option<bool>) {
    let source = match ac_line {
        0 => PowerSource::Battery,
        1 => PowerSource::Charger,
        _ => PowerSource::Unknown,
    };
    let has_battery = battery_flag & 128 == 0;
    let percent = (has_battery && battery_percent <= 100).then_some(battery_percent);
    (source, percent, Some(status_flag == 1))
}

/// Per-processor `(max, current, limit)` clocks folded into one
/// [`CpuClock`]; a processor rated 0 MHz says nothing and is skipped.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn fold_cpu_clock(processors: &[(u32, u32, u32)]) -> Option<CpuClock> {
    let rated: Vec<_> = processors.iter().filter(|(max, _, _)| *max > 0).collect();
    if rated.is_empty() {
        return None;
    }
    let count = rated.len() as u64;
    let current = rated
        .iter()
        .map(|(_, current, _)| u64::from(*current))
        .sum::<u64>()
        / count;
    Some(CpuClock {
        current_mhz: current as u32,
        max_mhz: rated.iter().map(|(max, _, _)| *max).max().unwrap_or(0),
        limit_percent: rated
            .iter()
            .map(|(max, _, limit)| (u64::from(*limit) * 100 / u64::from(*max)) as u32)
            .min()
            .unwrap_or(100),
    })
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1,
        IDXGIDevice, IDXGIFactory1,
    };
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::Win32::System::Power::{
        CallNtPowerInformation, GetSystemPowerStatus, PROCESSOR_POWER_INFORMATION,
        PowerGetActiveScheme, ProcessorInformation, SYSTEM_POWER_STATUS,
    };
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetActiveProcessorCount;
    use windows::core::{GUID, Interface, PCWSTR, s, w};

    use super::{
        CpuClock, MachineDisplay, MachineFacts, MachineGpu, MachineOs, MachinePower,
        driver_version_text, fold_cpu_clock, power_mode_name, power_plan_name, power_status_facts,
    };

    const ALL_PROCESSOR_GROUPS: u16 = 0xffff;

    pub(super) fn fill(facts: &mut MachineFacts) {
        facts.os = read_os();
        if facts.os.is_none() {
            facts.unread.push("os".to_string());
        }
        facts.cpu.model = registry_string(
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
        )
        .map(|model| model.trim().to_string());
        if facts.cpu.model.is_none() {
            facts.unread.push("cpu.model".to_string());
        }
        // SAFETY: plain call with no pointers.
        let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        facts.cpu.logical_cores = (cores > 0).then_some(cores);
        facts.memory_bytes = read_memory_bytes();
        if facts.memory_bytes.is_none() {
            facts.unread.push("memoryBytes".to_string());
        }
        match read_gpus() {
            Ok(gpus) => facts.gpus = gpus,
            Err(error) => facts.unread.push(format!("gpus: {error}")),
        }
        facts.hardware_gpu_scheduling = registry_dword(
            w!("SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers"),
            w!("HwSchMode"),
        )
        .and_then(|mode| match mode {
            2 => Some(true),
            1 => Some(false),
            _ => None,
        });
    }

    pub(super) fn with_power(mut power: MachinePower) -> MachinePower {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` is a live, correctly sized struct for the call.
        if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
            let (source, percent, saver) = power_status_facts(
                status.ACLineStatus,
                status.BatteryFlag,
                status.BatteryLifePercent,
                status.SystemStatusFlag,
            );
            power.source = source;
            power.battery_percent = percent;
            power.battery_saver = saver;
        }
        power.power_mode = read_overlay_scheme().map(|guid| power_mode_name(guid.to_u128()));
        power.power_plan = read_power_plan();
        power.cpu_clock = read_cpu_clock();
        power
    }

    fn read_os() -> Option<MachineOs> {
        let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let build = registry_string(key, w!("CurrentBuild"))?;
        let revision = registry_dword(key, w!("UBR"));
        let name = match build.parse::<u32>() {
            Ok(number) if number >= 22_000 => "Windows 11",
            Ok(_) => "Windows 10",
            Err(_) => "Windows",
        };
        Some(MachineOs {
            name: name.to_string(),
            version: registry_string(key, w!("DisplayVersion")),
            build: match revision {
                Some(revision) => format!("{build}.{revision}"),
                None => build,
            },
        })
    }

    fn read_memory_bytes() -> Option<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is a live struct whose length field is set.
        unsafe { GlobalMemoryStatusEx(&mut status) }
            .ok()
            .map(|()| status.ullTotalPhys)
    }

    fn read_gpus() -> windows::core::Result<Vec<MachineGpu>> {
        // SAFETY: plain factory creation; the factory is released on drop.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
        let mut gpus = Vec::new();
        let mut index = 0;
        loop {
            // SAFETY: the factory is live; DXGI_ERROR_NOT_FOUND ends the list.
            let adapter = match unsafe { factory.EnumAdapters1(index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            index += 1;
            if let Some(gpu) = read_gpu(&adapter)? {
                gpus.push(gpu);
            }
        }
        Ok(gpus)
    }

    fn read_gpu(adapter: &IDXGIAdapter1) -> windows::core::Result<Option<MachineGpu>> {
        // SAFETY: the adapter is live for the call.
        let description = unsafe { adapter.GetDesc1() }?;
        if description.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            return Ok(None);
        }
        // DXGI answers this only for IDXGIDevice (see
        // screen_capture::graphics_adapter_driver_identity).
        // SAFETY: the adapter is live for the call.
        let driver_version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
            .ok()
            .map(|version| driver_version_text(version as u64));
        let luid = description.AdapterLuid;
        Ok(Some(MachineGpu {
            name: utf16_until_nul(&description.Description),
            vendor_id: format!("0x{:04x}", description.VendorId),
            device_id: format!("0x{:04x}", description.DeviceId),
            driver_version,
            dedicated_video_memory_bytes: description.DedicatedVideoMemory as u64,
            shared_system_memory_bytes: description.SharedSystemMemory as u64,
            adapter_luid: format!("{:08x}{:08x}", luid.HighPart as u32, luid.LowPart),
            outputs: read_outputs(adapter),
        }))
    }

    fn read_outputs(adapter: &IDXGIAdapter1) -> Vec<MachineDisplay> {
        let mut outputs = Vec::new();
        let mut index = 0;
        // SAFETY: the adapter is live; any error ends the list.
        while let Ok(output) = unsafe { adapter.EnumOutputs(index) } {
            index += 1;
            // SAFETY: the output is live for the call.
            let Ok(description) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            let rect = description.DesktopCoordinates;
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: the device name is NUL-terminated by DXGI and `mode`
            // is a live struct whose size field is set.
            let refresh_hz = unsafe {
                EnumDisplaySettingsW(
                    PCWSTR(description.DeviceName.as_ptr()),
                    ENUM_CURRENT_SETTINGS,
                    &mut mode,
                )
            }
            .as_bool()
            .then_some(mode.dmDisplayFrequency)
            // 0 and 1 mean "the hardware default", not a rate.
            .filter(|hz| *hz > 1);
            outputs.push(MachineDisplay {
                name: utf16_until_nul(&description.DeviceName),
                width: rect.right.saturating_sub(rect.left).max(0) as u32,
                height: rect.bottom.saturating_sub(rect.top).max(0) as u32,
                refresh_hz,
            });
        }
        outputs
    }

    /// `PowerGetEffectiveOverlayScheme` is exported by powrprof.dll since
    /// Windows 10 1709 but missing from the `windows` crate's metadata, so
    /// it is looked up by name, once; an older Windows reads no power mode.
    fn read_overlay_scheme() -> Option<GUID> {
        type EffectiveOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
        static EFFECTIVE: std::sync::OnceLock<Option<EffectiveOverlay>> =
            std::sync::OnceLock::new();
        let effective = (*EFFECTIVE.get_or_init(|| {
            // SAFETY: a system library, from System32 only; the handle is
            // never freed, so the function stays.
            let library =
                unsafe { LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                    .ok()?;
            // SAFETY: the library handle is live and the name NUL-terminated.
            let address = unsafe { GetProcAddress(library, s!("PowerGetEffectiveOverlayScheme")) }?;
            // SAFETY: the export has this signature (powersetting.h).
            Some(unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, EffectiveOverlay>(
                    address,
                )
            })
        }))?;
        let mut guid = GUID::zeroed();
        // SAFETY: `guid` is a live GUID for the call to fill.
        (unsafe { effective(&mut guid) } == ERROR_SUCCESS.0).then_some(guid)
    }

    fn read_power_plan() -> Option<String> {
        let mut scheme: *mut GUID = std::ptr::null_mut();
        // SAFETY: Windows allocates the GUID; it is freed below.
        if unsafe { PowerGetActiveScheme(None, &mut scheme) } != ERROR_SUCCESS || scheme.is_null() {
            return None;
        }
        // SAFETY: the call succeeded, so `scheme` points at a live GUID.
        let name = power_plan_name(unsafe { *scheme }.to_u128());
        // SAFETY: `scheme` came from PowerGetActiveScheme, which asks for
        // LocalFree.
        unsafe { LocalFree(Some(HLOCAL(scheme.cast()))) };
        Some(name.to_string())
    }

    fn read_cpu_clock() -> Option<CpuClock> {
        // SAFETY: plain call with no pointers.
        let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
        if count == 0 {
            return None;
        }
        let mut processors = vec![PROCESSOR_POWER_INFORMATION::default(); count];
        // SAFETY: the buffer holds `count` entries, the size passed.
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                None,
                0,
                Some(processors.as_mut_ptr().cast()),
                (count * std::mem::size_of::<PROCESSOR_POWER_INFORMATION>()) as u32,
            )
        };
        if status.is_err() {
            return None;
        }
        let clocks: Vec<(u32, u32, u32)> = processors
            .iter()
            .map(|processor| (processor.MaxMhz, processor.CurrentMhz, processor.MhzLimit))
            .collect();
        fold_cpu_clock(&clocks)
    }

    fn registry_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `data` holds `size` bytes for a REG_DWORD.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut data).cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    fn registry_string(key: PCWSTR, value: PCWSTR) -> Option<String> {
        let mut size = 0u32;
        // SAFETY: a null buffer asks for the size only.
        let sized = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                value,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };
        if sized != ERROR_SUCCESS || size < 2 {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: the buffer holds `size` bytes.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                value,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (read == ERROR_SUCCESS)
            .then(|| utf16_until_nul(&buffer))
            .filter(|text| !text.is_empty())
    }

    fn utf16_until_nul(text: &[u16]) -> String {
        let end = text
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_modes_read_as_the_settings_slider_names() {
        assert_eq!(
            power_mode_name(0x961cc777_2547_4f9d_8174_7d86181b8a7a),
            "best-power-efficiency"
        );
        assert_eq!(power_mode_name(0), "balanced");
        assert_eq!(
            power_mode_name(0xded574b5_45a0_4f42_8737_46345c09c238),
            "best-performance"
        );
        assert_eq!(
            power_mode_name(0x12345678_9abc_def0_1234_56789abcdef0),
            "12345678-9abc-def0-1234-56789abcdef0"
        );
    }

    #[test]
    fn a_plan_someone_named_reads_as_custom() {
        assert_eq!(
            power_plan_name(0x381b4222_f694_41f0_9685_ff5bb260df2e),
            "balanced"
        );
        assert_eq!(
            power_plan_name(0x12345678_9abc_def0_1234_56789abcdef0),
            "custom"
        );
    }

    #[test]
    fn a_driver_version_reads_as_device_manager_prints_it() {
        let version = (31u64 << 48) | (101u64 << 16) | 4502;
        assert_eq!(driver_version_text(version), "31.0.101.4502");
    }

    #[test]
    fn power_status_tells_charger_battery_and_no_battery_apart() {
        assert_eq!(
            power_status_facts(0, 0, 64, 1),
            (PowerSource::Battery, Some(64), Some(true))
        );
        assert_eq!(
            power_status_facts(1, 8, 100, 0),
            (PowerSource::Charger, Some(100), Some(false))
        );
        // A desktop: no system battery, so no percent.
        assert_eq!(
            power_status_facts(1, 128, 255, 0),
            (PowerSource::Charger, None, Some(false))
        );
        assert_eq!(
            power_status_facts(255, 255, 255, 0),
            (PowerSource::Unknown, None, Some(false))
        );
    }

    #[test]
    fn the_cpu_clock_keeps_the_tightest_limit_against_each_cores_own_rating() {
        assert_eq!(fold_cpu_clock(&[]), None);
        assert_eq!(fold_cpu_clock(&[(0, 0, 0)]), None);
        // A capped laptop core: limited to 1100 of its 2419 MHz.
        assert_eq!(
            fold_cpu_clock(&[(2419, 1200, 2419), (2419, 1000, 1100)]),
            Some(CpuClock {
                current_mhz: 1100,
                max_mhz: 2419,
                limit_percent: 45,
            })
        );
        // A hybrid desktop: the efficient core's lower rating is no cap.
        assert_eq!(
            fold_cpu_clock(&[(3700, 3700, 3700), (3200, 3200, 3200)]),
            Some(CpuClock {
                current_mhz: 3450,
                max_mhz: 3700,
                limit_percent: 100,
            })
        );
    }

    #[test]
    fn the_power_line_names_what_was_read_and_skips_the_rest() {
        let power = MachinePower {
            source: PowerSource::Battery,
            battery_percent: Some(64),
            battery_saver: Some(false),
            power_mode: Some("best-power-efficiency".to_string()),
            power_plan: Some("balanced".to_string()),
            cpu_clock: Some(CpuClock {
                current_mhz: 1190,
                max_mhz: 2419,
                limit_percent: 100,
            }),
            high_qos: "opted out (speed and timer)".to_string(),
        };
        assert_eq!(
            power_summary("session start", &power),
            "Machine power at session start: on battery (64%), battery saver off, power mode best-power-efficiency, plan balanced, CPU 1190 of 2419 MHz (limit 100%), high QoS opted out (speed and timer)."
        );
        assert_eq!(
            power_summary("check start", &MachinePower::default()),
            "Machine power at check start: power source unknown."
        );
    }

    #[tokio::test]
    async fn a_reader_that_never_answers_costs_the_section_only() {
        static READING: AtomicBool = AtomicBool::new(false);
        let long = std::time::Duration::from_secs(30);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (ended, end) = tokio::sync::oneshot::channel::<()>();
        let stuck = within(std::time::Duration::from_millis(20), &READING, move || {
            let _ended = ended;
            let _ = held.recv();
        })
        .await;
        assert_eq!(stuck, None);
        // Still stuck: the next one is turned away and never starts a read.
        // (An admitted read would answer `Some`; a panic would read as `None`.)
        assert_eq!(within(long, &READING, || ()).await, None);
        drop(release);
        let _ = end.await;
        // `ended` drops just before the place does.
        while READING.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        assert_eq!(within(long, &READING, || 7).await, Some(7));
        // A read that panics gives its place back too.
        assert_eq!(
            within(long, &READING, || panic!("read failed")).await,
            None::<()>
        );
        assert_eq!(within(long, &READING, || 8).await, Some(8));
    }

    /// The facts this machine reports, read for real (`-- --nocapture`
    /// prints them). Only what every Windows host has is asserted: a CI VM
    /// may have no GPU driver and no known power source.
    #[cfg(target_os = "windows")]
    #[test]
    fn this_windows_machine_reads_its_facts() {
        let facts = sample();
        eprintln!("{}", serde_json::to_string_pretty(&facts).unwrap());
        assert!(facts.os.is_some(), "{facts:?}");
        assert!(facts.cpu.model.is_some(), "{facts:?}");
        assert!(facts.cpu.logical_cores.is_some(), "{facts:?}");
        assert!(
            facts.memory_bytes.is_some_and(|bytes| bytes > 0),
            "{facts:?}"
        );
    }
}

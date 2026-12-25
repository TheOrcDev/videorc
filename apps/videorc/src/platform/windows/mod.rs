//! Windows (plan 260 platform fill-ins, C4): the Win32 calls behind
//! [`Platform`]. Hide from stream uses `SetWindowDisplayAffinity
//! (WDA_EXCLUDEFROMCAPTURE)`, matching Electron's `setContentProtection`
//! and the backend's D3D11 presenter path. Follow's front-app watcher is
//! [`front_app`]. Smoke place/raise use `SetWindowPos` without activation.

pub mod contrast;
pub mod front_app;
mod power;
pub mod spelling;
pub mod window_capture;
pub mod window_hooks;

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use videorc_app_core::desktop::permissions::{MediaAccessPermission, MediaAccessStatus};
use windows::Devices::Enumeration::{DeviceAccessInformation, DeviceAccessStatus, DeviceClass};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Globalization::{
    GetLocaleInfoEx, GetUserDefaultLocaleName, LOCALE_STIMEFORMAT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowDisplayAffinity, SetWindowPos, WDA_EXCLUDEFROMCAPTURE,
    WDA_MONITOR, WDA_NONE,
};

use super::{OsResult, Platform, ScreenFrame, SmokeWindowLevel};

/// Registers Electron's AppUserModelID (`dev.theorcdev.videorc`) for this
/// process so Windows toast notifications and Start Menu/taskbar pinning match
/// the installed shortcut and Electron's `app.setAppUserModelId`.
pub fn set_app_user_model_id(app_id: &str) {
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    let wide: Vec<u16> = app_id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 string.
    let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(wide.as_ptr()) };
    if hr < 0 {
        eprintln!(
            "[videorc-app] SetCurrentProcessExplicitAppUserModelID({app_id}) failed: 0x{:08x}",
            hr as u32
        );
    }
}

/// The variable gpui-pre-windows reads as it creates each window
/// (`platform.rs`): `1` or `true` draws the window through a plain HWND
/// flip swap chain instead of a DirectComposition visual.
const GPUI_DISABLE_DIRECT_COMPOSITION: &str = "GPUI_DISABLE_DIRECT_COMPOSITION";

/// The value to give `GPUI_DISABLE_DIRECT_COMPOSITION`, or `None` when the
/// user set a value (so `0` keeps DirectComposition on).
fn direct_composition_override(current: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    current.is_none_or(|value| value.is_empty()).then_some("1")
}

/// Issue #3113: GPUI draws every window into a premultiplied-alpha
/// DirectComposition swap chain, so DWM blends each one as a see-through
/// layer. Videorc's windows are opaque (the root paints `glass_solid`), so a
/// plain HWND swap chain shows the same pixels for less DWM work: in 1080p30
/// takes with the Studio open on a GTX 1650 SUPER, DWM's share of the 3D
/// engine fell from 6.8% to 4.6% on average (Mica or opaque backdrop
/// alike). On the Iris Xe tester's laptop DWM held 47% of a full 3D engine,
/// and Quick Sync waited behind it. Runs at the top of `main`, before any
/// thread.
pub fn prefer_hwnd_swap_chains() {
    let current = std::env::var_os(GPUI_DISABLE_DIRECT_COMPOSITION);
    if let Some(value) = direct_composition_override(current.as_deref()) {
        // SAFETY: called at the top of `main`, before any other thread
        // exists, so nothing reads the environment concurrently.
        unsafe { std::env::set_var(GPUI_DISABLE_DIRECT_COMPOSITION, value) };
    }
}

/// Makes sure the toast identity's key (`HKCU\Software\Classes\AppUserModelId
/// \<app_id>`) is whole before any toast: `DisplayName`, and in a package the
/// `IconUri` of its Videorc icon. The installer writes it; this repairs an
/// install made before it did, so GPUI never creates the identity on the fly
/// just before the first toast. A failure is logged and the launch goes on.
pub fn ensure_toast_identity(app_id: &str) {
    use videorc_app_core::desktop::windows_toast_identity::{
        DISPLAY_NAME_VALUE, ICON_URI_VALUE, Registered, aumid_key, packaged_icon, repairs,
    };

    let exists = |path: &std::path::Path| path.is_file();
    let icon = std::env::current_exe().ok().and_then(|exe| {
        videorc_app_core::bundled::packaged_resources_dir(&exe, |name| std::env::var(name).ok())
            .and_then(|resources| packaged_icon(&resources, exists))
    });
    let key = match windows_registry::CURRENT_USER.create(aumid_key(app_id)) {
        Ok(key) => key,
        Err(error) => {
            eprintln!("[videorc-app] could not open the toast identity's key: {error}");
            return;
        }
    };
    let current = Registered {
        display_name: key.get_string(DISPLAY_NAME_VALUE).ok(),
        icon_uri: key.get_string(ICON_URI_VALUE).ok(),
    };
    for (name, value) in repairs(&current, icon.as_deref(), exists) {
        if let Err(error) = key.set_string(name, &value) {
            eprintln!("[videorc-app] could not write the toast identity's {name}: {error}");
        }
    }
}

/// Why the last update did not install, as the installer left it, once: both
/// values go as they are read (`videorc_updater::windows_install`).
pub fn take_failed_update(
    current: &str,
) -> Option<videorc_app_core::updater::rules::windows_install::FailedUpdate> {
    use videorc_app_core::updater::rules::windows_install::{
        INSTALL_REG_KEY, UPDATE_FAILURE_CODE_VALUE, UPDATE_FAILURE_VERSION_VALUE, failed_update,
    };

    let key = windows_registry::CURRENT_USER
        .options()
        .read()
        .write()
        .open(INSTALL_REG_KEY)
        .ok()?;
    let code = key.get_u32(UPDATE_FAILURE_CODE_VALUE).ok();
    let version = key.get_string(UPDATE_FAILURE_VERSION_VALUE).ok();
    for name in [UPDATE_FAILURE_CODE_VALUE, UPDATE_FAILURE_VERSION_VALUE] {
        let _ = key.remove_value(name);
    }
    failed_update(code, version.as_deref(), current)
}

/// How long this process has existed, in milliseconds: from its creation
/// (`GetProcessTimes`) to now (`GetSystemTimePreciseAsFileTime`), so the
/// loader's time before `main` counts. `None` when Windows does not answer.
pub fn process_age_ms() -> Option<f64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user, mut now) = (zero, zero, zero, zero, zero);
    // SAFETY: the current-process pseudo handle needs no closing, and every
    // pointer is to a local FILETIME.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: writes one FILETIME.
    unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
    // FILETIME counts 100 ns ticks.
    Some(ticks(now).checked_sub(ticks(created))? as f64 / 10_000.0)
}

/// The second launch grants foreground access to the primary before sending
/// the handoff so the primary can focus its main window on receipt.
pub fn allow_handoff_focus(pid: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    if pid == 0 || pid == ASFW_ANY {
        return;
    }
    // SAFETY: this is a specific process ID from the instance descriptor.
    if unsafe { AllowSetForegroundWindow(pid) } == 0 {
        let error = std::io::Error::last_os_error();
        eprintln!("[videorc-app] could not grant foreground access to pid {pid}: {error}");
    }
}

/// Windows' version as `major.minor.build` (Electron's `os.release()`), from
/// `RtlGetVersion`, which reports the real build (`GetVersionEx` is shimmed
/// for an app without a compatibility manifest). `None` when it fails.
pub fn os_release() -> Option<String> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: a zeroed plain struct with its size set, as the API requires.
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: `info` is a valid, sized OSVERSIONINFOW.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status != 0 {
        return None;
    }
    Some(format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

/// P1522, Electron's `enforceWindowsVersionFloor`: below Windows 11 the app
/// shows an error dialog and quits. Returns `true` when the launch must stop.
/// `VIDEORC_ALLOW_UNSUPPORTED_WINDOWS=1` lets a dev or lab box through.
///
/// The dialog is the native message box (Electron's `showMessageBoxSync`), with
/// Electron's title, message, detail and one "Quit" button. `MessageBoxW` has
/// no labelled buttons, and `TaskDialogIndirect` needs a common-controls v6
/// manifest the app does not embed (a missing import would stop the app from
/// starting at all), so a CBT hook on this thread relabels the box's OK button
/// as the box activates ([`floor_button_hook`]). The box still returns `IDOK`.
pub fn enforce_windows_floor() -> bool {
    use videorc_app_core::desktop::windows_floor::{
        ALLOW_UNSUPPORTED_ENV, DIALOG_MESSAGE, DIALOG_TITLE, WindowsFloor, dialog_detail, verdict,
    };
    let release = debug_release_override().or_else(os_release);
    let allow = std::env::var(ALLOW_UNSUPPORTED_ENV).ok();
    match verdict(release.as_deref(), allow.as_deref()) {
        WindowsFloor::Supported => false,
        WindowsFloor::Bypassed { release } => {
            eprintln!(
                "[videorc-app] Windows version floor bypassed (build {release}); unsupported setup."
            );
            false
        }
        WindowsFloor::Unsupported { release } => {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
            };
            let text = wide(&format!("{DIALOG_MESSAGE}\n\n{}", dialog_detail(&release)));
            let title = wide(DIALOG_TITLE);
            // Removed when it drops, once the modal box has returned.
            let hook = FloorButtonHook::install();
            if hook.is_none() {
                eprintln!(
                    "[videorc-app] the Windows 11 dialog's Quit label hook failed; it shows OK"
                );
            }
            // SAFETY: both strings are NUL-terminated UTF-16; no owner window.
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
                )
            };
            drop(hook);
            true
        }
    }
}

/// A debug build's stand-in for the Windows version
/// (`VIDEORC_DEBUG_WINDOWS_RELEASE`, `major.minor.build`), so the parity proof
/// can show the Windows 11 dialog on a Windows 11 machine (P1522). A release
/// build never reads it.
fn debug_release_override() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("VIDEORC_DEBUG_WINDOWS_RELEASE")
        .ok()
        .filter(|release| !release.trim().is_empty())
}

/// The Windows 11 dialog's CBT hook on this thread ([`floor_button_hook`]),
/// removed when this guard drops.
struct FloorButtonHook(windows_sys::Win32::UI::WindowsAndMessaging::HHOOK);

impl FloorButtonHook {
    /// Installs the hook on this thread, or `None` when Windows refuses it.
    fn install() -> Option<Self> {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_CBT};
        // SAFETY: a hook on this thread only (no module handle) with a
        // `'static` procedure; `Drop` removes it.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_CBT,
                Some(floor_button_hook),
                std::ptr::null_mut(),
                GetCurrentThreadId(),
            )
        };
        (!hook.is_null()).then_some(Self(hook))
    }
}

impl Drop for FloorButtonHook {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx;
        // SAFETY: the live hook `install` put in, removed once.
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// `text` as NUL-terminated UTF-16.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The Windows 11 dialog's CBT hook: as the message box activates
/// (`HCBT_ACTIVATE`, its `HWND` in `wparam`), its OK button takes Electron's
/// "Quit" label. Every call is passed on unchanged.
unsafe extern "system" fn floor_button_hook(
    code: i32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use videorc_app_core::desktop::windows_floor::DIALOG_BUTTON;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HCBT_ACTIVATE, IDOK, SetDlgItemTextW,
    };
    if code == HCBT_ACTIVATE as i32 {
        let label = wide(DIALOG_BUTTON);
        // SAFETY: `wparam` is the activating window: the message box, the
        // only window this thread has before the app starts. `label` is
        // NUL-terminated UTF-16 that outlives the call.
        unsafe { SetDlgItemTextW(wparam as _, IDOK, label.as_ptr()) };
    }
    // SAFETY: the hook's own arguments, passed on as a CBT hook must.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// The user's way of writing a day and a time (`format::day_label`): the
/// user locale's region ("en-GB") and its time format's hour cycle ("HH:mm"
/// is 24-hour, "h:mm tt" 12-hour), as Settings → Time & language sets them.
pub fn date_style() -> Option<videorc_app_core::format::DateStyle> {
    // LOCALE_NAME_MAX_LENGTH is 85 UTF-16 units, with the terminator.
    let mut name = [0u16; 85];
    // SAFETY: the buffer and its length in UTF-16 units are both ours.
    let name_len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if name_len <= 1 {
        return None;
    }
    let mut time = [0u16; 80];
    // SAFETY: `name` is NUL-terminated by the call above; `time` and its
    // length in UTF-16 units are ours.
    let time_len = unsafe {
        GetLocaleInfoEx(
            name.as_ptr(),
            LOCALE_STIMEFORMAT,
            time.as_mut_ptr(),
            time.len() as i32,
        )
    };
    let locale = String::from_utf16_lossy(&name[..name_len as usize - 1]);
    let twenty_four_hour = (time_len > 1)
        .then(|| String::from_utf16_lossy(&time[..time_len as usize - 1]).contains('H'));
    Some(videorc_app_core::format::DateStyle::for_locale(
        &locale,
        twenty_four_hour,
    ))
}

/// Whether a Windows contrast theme is on now (`SPI_GETHIGHCONTRAST`'s
/// `HCF_HIGHCONTRASTON`), what Chromium's `prefers-contrast: more` follows.
/// Read at start, and again by [`contrast::watch`] when a setting changes
/// (gpui-pre-windows keeps `SPI_SETHIGHCONTRAST` to itself, #2990).
pub fn high_contrast_on() -> bool {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    let mut high_contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: `high_contrast` is ours, its `cbSize` set as the call asks;
    // nothing is written back to the user's settings (`fWinIni` 0).
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            high_contrast.cbSize,
            (&raw mut high_contrast).cast(),
            0,
        )
    };
    read != 0 && high_contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

/// The system colours now (`GetSysColor`), for the kit's forced palette
/// while a contrast theme is on ([`contrast::read`] reads them only then).
pub fn system_colors() -> videorc_kit::theme::SystemColors {
    use videorc_app_core::desktop::windows_contrast::{SYSTEM_COLOR_INDEXES, colorref_rgba};
    use windows_sys::Win32::Graphics::Gdi::GetSysColor;

    // SAFETY: GetSysColor reads a system colour by index; every index here
    // is one Windows defines.
    let [
        window,
        window_text,
        highlight,
        highlight_text,
        hotlight,
        button_face,
        button_text,
    ] = SYSTEM_COLOR_INDEXES.map(|index| colorref_rgba(unsafe { GetSysColor(index as _) }));
    videorc_kit::theme::SystemColors {
        window,
        window_text,
        highlight,
        highlight_text,
        hotlight,
        button_face,
        button_text,
    }
}

/// The window's `HWND`, from the handle GPUI hands out.
fn hwnd(window: &Window) -> OsResult<HWND> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| format!("no window handle: {error}"))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err("not a Win32 window".into());
    };
    Ok(handle.hwnd.get() as HWND)
}

/// Takes the window off screen without closing it (`SW_HIDE`).
pub fn hide_window(window: &Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    if let Ok(hwnd) = hwnd(window) {
        // SAFETY: a live window on this process's UI thread.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

/// Set Windows' DWM immersive dark-mode attribute on `window`'s caption bar so
/// Light/Dark/System theme changes keep every native title bar aligned with
/// Videorc's appearance instead of sticking to Windows' OS theme.
pub fn set_title_bar_dark_mode(window: &Window, dark: bool) -> OsResult<()> {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::core::BOOL;
    let hwnd = hwnd(window)?;
    let value: BOOL = i32::from(dark);
    // SAFETY: live HWND from this process's window; `value` is a stack `BOOL`
    // matching `DWMWA_USE_IMMERSIVE_DARK_MODE`.
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const value).cast(),
            std::mem::size_of::<BOOL>() as u32,
        )
    };
    if hr < 0 {
        return Err(format!(
            "DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE, {dark}) failed: 0x{:08x}",
            hr as u32
        ));
    }
    Ok(())
}

/// The smoke read of `window`'s display affinity (P1547, P1548):
/// `exclude-from-capture` while Hide from stream protects it, `none` when
/// every capture app sees it, `monitor` for the older black-box affinity.
pub fn display_affinity(window: &Window) -> &'static str {
    let Ok(hwnd) = hwnd(window) else {
        return "unknown";
    };
    let mut affinity = 0u32;
    // SAFETY: live HWND from this process's window; affinity out-param.
    if unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) } == 0 {
        return "unknown";
    }
    match affinity {
        WDA_NONE => "none",
        WDA_EXCLUDEFROMCAPTURE => "exclude-from-capture",
        WDA_MONITOR => "monitor",
        _ => "unknown",
    }
}

/// The smoke read of whether `window` is minimized (`IsIconic`), as
/// macOS's `isMiniaturized`: P1521's second launch must bring it back.
pub fn is_window_minimized(window: &Window) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
    // SAFETY: live HWND from this process's window.
    hwnd(window).is_ok_and(|hwnd| unsafe { IsIconic(hwnd) } != 0)
}

/// The smokes' read of `window`'s frame as Windows holds it (P043, P045,
/// P046): its title, the DWM system backdrop (`mica` is
/// `DWMSBT_MAINWINDOW`, which GPUI sets for `MicaBackdrop`) and the height
/// of the title bar the OS draws above the client area, in physical pixels.
pub fn smoke_frame(window: &Window) -> serde_json::Value {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    };
    let hwnd = match hwnd(window) {
        Ok(hwnd) => hwnd,
        Err(error) => return serde_json::json!({ "error": error }),
    };
    // SAFETY: live HWND from this process's window; the buffer holds the
    // title's length plus its NUL.
    let title = unsafe {
        let length = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buffer = vec![0u16; length + 1];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0);
        String::from_utf16_lossy(&buffer[..copied as usize])
    };
    let mut backdrop: i32 = -1;
    // SAFETY: live HWND; `backdrop` is the `DWM_SYSTEMBACKDROP_TYPE` (an
    // `i32`) the attribute reads into.
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&raw mut backdrop).cast(),
            std::mem::size_of::<i32>() as u32,
        )
    };
    let backdrop = match (read >= 0, backdrop) {
        (false, _) => "unreadable",
        (true, 0) => "auto",
        (true, 1) => "none",
        (true, 2) => "mica",
        (true, 3) => "acrylic",
        (true, 4) => "mica-alt",
        (true, _) => "other",
    };
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut client = POINT { x: 0, y: 0 };
    // SAFETY: live HWND; both out-parameters are stack values.
    let title_bar = unsafe {
        (GetWindowRect(hwnd, &raw mut frame) != 0 && ClientToScreen(hwnd, &raw mut client) != 0)
            .then(|| client.y - frame.top)
    };
    serde_json::json!({
        "title": title,
        "backdrop": backdrop,
        "titleBarHeight": title_bar,
    })
}

/// Use native monitor coordinates for remote placement, including mixed-DPI
/// desktops. GPUI's per-display logical coordinates cannot be passed directly
/// to SetWindowPos. IDs and enumeration order still come from GPUI.
pub fn remote_display(id: u64) -> Option<videorc_app_core::studio::remote_screens::RemoteDisplay> {
    use videorc_app_core::desktop::window_frames::Rect;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: GPUI display IDs are live HMONITORs; info has its required size.
    if unsafe { GetMonitorInfoW(id as usize as _, &mut info) } == 0 {
        return None;
    }
    let rect = |r: windows_sys::Win32::Foundation::RECT| {
        Rect::new(
            f64::from(r.left),
            f64::from(r.top),
            f64::from(r.right - r.left),
            f64::from(r.bottom - r.top),
        )
    };
    Some(videorc_app_core::studio::remote_screens::RemoteDisplay {
        id: id.to_string(),
        name: String::new(),
        bounds: rect(info.rcMonitor),
        work_area: rect(info.rcWork),
        primary: info.dwFlags & 1 != 0,
    })
}

/// What GPUI adds around a window's bounds on Windows: a standard window's
/// title bar and resize borders (`WS_OVERLAPPEDWINDOW`), measured at 96 DPI
/// so they are in the logical pixels GPUI's display bounds use, split as
/// GPUI splits them ([`FrameInsets::split_evenly`]). W199: the first window
/// opened under the screen's top edge and behind the taskbar on 1280×800.
///
/// [`FrameInsets::split_evenly`]: videorc_app_core::desktop::window_frames::FrameInsets::split_evenly
pub fn window_frame_insets() -> videorc_app_core::desktop::window_frames::FrameInsets {
    use videorc_app_core::desktop::window_frames::FrameInsets;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
    use windows_sys::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is a valid, writable RECT for the call's duration.
    if unsafe { AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0, 96) } == 0 {
        // Windows 10 and 11's frame at 96 DPI.
        return FrameInsets::split_evenly(16.0, 39.0);
    }
    FrameInsets::split_evenly(
        f64::from(rect.right - rect.left),
        f64::from(rect.bottom - rect.top),
    )
}

pub struct WindowsOs;

impl Platform for WindowsOs {
    fn name(&self) -> &'static str {
        "windows"
    }

    /// `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`, what Electron's
    /// `setContentProtection(true)` sets on Windows. Content protection is
    /// the only Hide from stream route here (macOS uses the capture filter);
    /// Notes always, and the Stream Manager while its switch is on.
    fn set_hidden_from_capture(&self, window: &Window, hidden: bool) -> OsResult<Option<u64>> {
        let hwnd = hwnd(window)?;
        let affinity = if hidden {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: a live HWND from this process's window; affinity is one of
        // the documented WINDOW_DISPLAY_AFFINITY values.
        let ok = unsafe { SetWindowDisplayAffinity(hwnd, affinity) };
        if ok == 0 {
            return Err(format!(
                "SetWindowDisplayAffinity({}) failed",
                if hidden {
                    "WDA_EXCLUDEFROMCAPTURE"
                } else {
                    "WDA_NONE"
                }
            ));
        }
        if hidden {
            let mut readback = 0u32;
            // SAFETY: same HWND; affinity out-param.
            let read_ok = unsafe { GetWindowDisplayAffinity(hwnd, &mut readback) };
            if read_ok == 0 || readback != WDA_EXCLUDEFROMCAPTURE {
                return Err("the window's display affinity did not stick".into());
            }
        }
        // Windows has no ScreenCaptureKit-style window number for the
        // backend filter; content protection is the whole route.
        Ok(None)
    }

    /// Electron's `setBounds` on Windows: top-left screen points, shown
    /// without taking focus (`SWP_NOACTIVATE`). `SetWindowPos` takes
    /// physical pixels, so the points are scaled by the window's own factor
    /// (a 1120-point Stream Manager on a 125 % display is 1400 pixels wide).
    fn set_window_frame(&self, window: &Window, frame: ScreenFrame) -> OsResult<()> {
        let scale = f64::from(window.scale_factor());
        set_native_frame(
            window,
            ScreenFrame {
                x: frame.x * scale,
                y: frame.y * scale,
                width: frame.width * scale,
                height: frame.height * scale,
            },
        )
    }

    /// The Screen key's placement takes `window_frame`'s own coordinates,
    /// which are already physical pixels (`GetWindowRect`).
    fn set_remote_window_frame(&self, window: &Window, frame: ScreenFrame) -> OsResult<()> {
        set_native_frame(window, frame)
    }

    fn window_frame(
        &self,
        window: &Window,
    ) -> OsResult<videorc_app_core::desktop::window_frames::Rect> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut rect = RECT::default();
        // SAFETY: live HWND and writable RECT. Read native coordinates, not
        // GPUI's cached origin (the WM_MOVE callback runs after this intent).
        if unsafe { GetWindowRect(hwnd(window)?, &mut rect) } == 0 {
            return Err("GetWindowRect failed".into());
        }
        Ok(videorc_app_core::desktop::window_frames::Rect::new(
            f64::from(rect.left),
            f64::from(rect.top),
            f64::from(rect.right - rect.left),
            f64::from(rect.bottom - rect.top),
        ))
    }

    /// `WM_SIZING` keeps the content at `aspect` (gap L3,
    /// [`window_hooks::lock_aspect`]).
    fn lock_content_aspect(
        &self,
        window: &Window,
        aspect: (f64, f64),
        min: (f64, f64),
    ) -> OsResult<()> {
        window_hooks::lock_aspect(window, aspect, min)
    }

    /// The monitor's work area less the window's real frame (gap L3,
    /// [`window_hooks::content_room`]).
    fn content_room(&self, window: &Window) -> OsResult<f64> {
        window_hooks::content_room(window)
    }

    /// The content resized, the window kept inside its monitor's work area
    /// (gap L3, [`window_hooks::content_resize`]).
    fn content_resize(&self, window: &Window, size: (f64, f64)) -> OsResult<Box<dyn FnOnce()>> {
        window_hooks::content_resize(window, size)
    }

    fn window_shown(&self, window: &Window) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        hwnd(window).is_ok_and(|hwnd| unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 })
    }

    fn show_window(&self, window: &Window, focus: bool) -> OsResult<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SetForegroundWindow,
            ShowWindow,
        };
        let hwnd = hwnd(window)?;
        // SAFETY: hwnd is a live window on this process's UI thread.
        unsafe {
            if focus {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else if IsWindowVisible(hwnd) == 0 {
                    ShowWindow(hwnd, SW_SHOW);
                }
                // A visible window can already be snapped or maximized.
                SetForegroundWindow(hwnd);
            } else {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(())
    }

    fn return_screen_key_focus(&self, window: &Window) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GW_HWNDNEXT, GetWindow, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
        };
        let Ok(own) = hwnd(window) else {
            return;
        };
        // Skip our own windows, just as Electron's bounded blur loop does.
        unsafe {
            let mut next = GetWindow(own, GW_HWNDNEXT);
            for _ in 0..128 {
                if next.is_null() {
                    break;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(next, &mut pid);
                if pid != std::process::id() && IsWindowVisible(next) != 0 {
                    SetForegroundWindow(next);
                    break;
                }
                next = GetWindow(next, GW_HWNDNEXT);
            }
        }
    }

    /// Smoke `raise-window`: topmost (floating / screen-saver) without focus.
    fn raise_window(&self, window: &Window, level: SmokeWindowLevel) -> OsResult<()> {
        let hwnd = hwnd(window)?;
        let after = match level {
            SmokeWindowLevel::Floating => HWND_TOPMOST,
            // Windows has no AppKit screen-saver level; TOPMOST is the
            // closest match for the invisibility smokes' motion stimulus.
            SmokeWindowLevel::ScreenSaver => HWND_TOPMOST,
        };
        // SAFETY: live HWND; NOMOVE/NOSIZE keep the frame, NOACTIVATE skips focus.
        let ok = unsafe {
            SetWindowPos(
                hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if ok == 0 {
            return Err(format!("SetWindowPos(raise {}) failed", level.id()));
        }
        Ok(())
    }

    fn set_keep_on_top(&self, window: &Window, on_top: bool) -> OsResult<()> {
        let hwnd = hwnd(window)?;
        let after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: a live window on this process's UI thread. The flags
        // change its Z-order without moving, resizing or activating it.
        let changed = unsafe {
            SetWindowPos(
                hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        if changed == 0 {
            return Err(format!(
                "SetWindowPos(Keep on top): {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn keep_display_awake(&self, reason: &str) -> OsResult<u32> {
        power::hold(reason)
    }

    fn release_display(&self, blocker: u32) -> OsResult<()> {
        power::release(blocker)
    }

    fn bundle_id(&self) -> Option<String> {
        None
    }

    /// Electron's `getMediaAccessStatus` on Windows: the camera and
    /// microphone privacy switches as `DeviceAccessInformation` reads them
    /// for this app. Windows keeps no per-app screen grant, so the screen is
    /// `not-applicable` (Electron's snapshot never reads it off macOS).
    fn media_access(&self, permission: MediaAccessPermission) -> OsResult<MediaAccessStatus> {
        let class = match permission {
            MediaAccessPermission::Camera => DeviceClass::VideoCapture,
            MediaAccessPermission::Microphone => DeviceClass::AudioCapture,
            MediaAccessPermission::Screen => return Ok(MediaAccessStatus::NotApplicable),
        };
        let status = DeviceAccessInformation::CreateFromDeviceClass(class)
            .and_then(|info| info.CurrentStatus())
            .map_err(|error| format!("DeviceAccessInformation: {error}"))?;
        Ok(media_access_status(status))
    }
}

/// Electron's `ConvertDeviceAccessStatus`: never asked, allowed, turned off
/// by a policy or the device-wide switch, or turned off by the user.
fn media_access_status(status: DeviceAccessStatus) -> MediaAccessStatus {
    match status {
        DeviceAccessStatus::Unspecified => MediaAccessStatus::NotDetermined,
        DeviceAccessStatus::Allowed => MediaAccessStatus::Granted,
        DeviceAccessStatus::DeniedBySystem => MediaAccessStatus::Restricted,
        DeviceAccessStatus::DeniedByUser => MediaAccessStatus::Denied,
        _ => MediaAccessStatus::Unknown,
    }
}

/// `SetWindowPos` in physical pixels, shown without taking focus.
fn set_native_frame(window: &Window, frame: ScreenFrame) -> OsResult<()> {
    let hwnd = hwnd(window)?;
    let x = frame.x.round() as i32;
    let y = frame.y.round() as i32;
    let cx = frame.width.round().max(1.0) as i32;
    let cy = frame.height.round().max(1.0) as i32;
    // SAFETY: live HWND; flags keep Z-order and skip activation.
    let ok = unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOP,
            x,
            y,
            cx,
            cy,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    };
    if ok == 0 {
        return Err("SetWindowPos(place) failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_draw_without_direct_composition_unless_the_user_says_otherwise() {
        use std::ffi::OsStr;
        assert_eq!(direct_composition_override(None), Some("1"));
        assert_eq!(direct_composition_override(Some(OsStr::new(""))), Some("1"));
        // A value the user set stays: `0` keeps DirectComposition on.
        assert_eq!(direct_composition_override(Some(OsStr::new("0"))), None);
        assert_eq!(direct_composition_override(Some(OsStr::new("1"))), None);
        assert_eq!(direct_composition_override(Some(OsStr::new("true"))), None);
    }

    #[test]
    fn device_access_reads_as_electron_words() {
        let cases = [
            (
                DeviceAccessStatus::Unspecified,
                MediaAccessStatus::NotDetermined,
            ),
            (DeviceAccessStatus::Allowed, MediaAccessStatus::Granted),
            (
                DeviceAccessStatus::DeniedBySystem,
                MediaAccessStatus::Restricted,
            ),
            (DeviceAccessStatus::DeniedByUser, MediaAccessStatus::Denied),
            (DeviceAccessStatus(99), MediaAccessStatus::Unknown),
        ];
        for (status, words) in cases {
            assert_eq!(media_access_status(status), words);
        }
    }

    #[test]
    fn the_screen_keeps_no_grant_on_windows() {
        assert_eq!(
            WindowsOs.media_access(MediaAccessPermission::Screen),
            Ok(MediaAccessStatus::NotApplicable)
        );
    }

    /// This PC's real switches: whatever they are, the read answers one of
    /// Electron's words, never `unknown`, so first-run's rows can load.
    #[test]
    fn camera_and_microphone_are_read_from_the_os() {
        for permission in [
            MediaAccessPermission::Camera,
            MediaAccessPermission::Microphone,
        ] {
            let status = WindowsOs.media_access(permission).expect("read");
            assert_ne!(status, MediaAccessStatus::Unknown, "{permission:?}");
        }
    }
}

#[cfg(test)]
mod windows_floor_tests {
    /// The real build reads back (the runner's own Windows): the floor never
    /// sees "unknown" on a working machine. No number is asserted: runner
    /// images differ, and the decision itself is tested in app-core.
    #[test]
    fn this_windows_reports_a_readable_build() {
        let release = super::os_release().expect("RtlGetVersion answers");
        assert!(
            videorc_app_core::desktop::windows_floor::build_number(&release).is_some(),
            "{release}"
        );
    }
}

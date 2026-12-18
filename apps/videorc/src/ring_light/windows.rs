//! The Windows presenter (plan 263 R8), for the GPUI Windows app: the
//! backend capture outline's recipe (`windows_capture_outline.rs`), in the
//! app's own `windows-sys`.
//!
//! - **Windows:** one layered popup per lit edge strip (top and bottom the
//!   full width, left and right between them), `WS_EX_LAYERED |
//!   WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
//!   WS_EX_TOPMOST`: click-through, never focused, off the taskbar and
//!   Alt-Tab, over other apps.
//! - **Out of every capture:** `SetWindowDisplayAffinity(WDA_EXCLUDEFROM
//!   CAPTURE)` before a window first shows (Windows 10 2004 and later; the
//!   GPUI app's floor is Windows 11). Unlike macOS this hides the light from
//!   other apps' captures too, so the presenter confirms the exclusion
//!   itself ([`Presenter::self_excluded`]); a refused call says it shows.
//! - **Draw:** each strip is a premultiplied BGRA bitmap filled from the
//!   core's [`band_coverage`] (the same falloff and rounded corners as the
//!   macOS gradients), handed over once with `UpdateLayeredWindow`. Lit or
//!   clear is the blend's constant alpha alone, with no new bitmap.
//! - **Screens:** `EnumDisplayMonitors`, by device name (`\\.\DISPLAY1`),
//!   with the monitor's friendly name and its effective DPI.

use std::ffi::c_void;
use std::sync::OnceLock;

use serde_json::{Value, json};
use videorc_app_core::ring_light::{
    DisplayId, Look, ScreenInfo, band_coverage, band_layout, coverage_strips,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DISPLAY_DEVICEW, DeleteDC, DeleteObject,
    EnumDisplayDevicesW, EnumDisplayMonitors, GetDC, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW, ReleaseDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowDisplayAffinity,
    GetWindowLongPtrW, HWND_TOPMOST, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_sys::core::BOOL;

use super::Presenter;

const CLASS_NAME: &str = "VideorcRingLight";
/// `MONITORINFOF_PRIMARY`.
const PRIMARY: u32 = 1;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// One monitor, in physical pixels.
#[derive(Clone)]
struct WinScreen {
    info: ScreenInfo,
    rect: RECT,
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: `data` is the `Vec<HMONITOR>` `read_screens` lent for the
    // call's duration.
    let monitors = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    1
}

/// The monitors, the primary one marked main.
fn read_screens() -> Vec<WinScreen> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: no clip, the callback above, and our vector for its data.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            &mut monitors as *mut Vec<HMONITOR> as LPARAM,
        );
    }
    monitors
        .into_iter()
        .filter_map(|monitor| {
            let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: a monitor the system just listed, and the EX struct
            // whose size says so.
            let read = unsafe {
                GetMonitorInfoW(
                    monitor,
                    &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
                )
            };
            if read == 0 {
                return None;
            }
            let device = from_wide(&info.szDevice);
            let (mut dpi_x, mut dpi_y) = (96_u32, 96_u32);
            // SAFETY: the same monitor and two out values.
            let dpi_read =
                unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
            let scale = if dpi_read == 0 && dpi_x > 0 {
                f64::from(dpi_x) / 96.0
            } else {
                1.0
            };
            let mut display: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            display.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            let device_name = wide(&device);
            // SAFETY: the adapter's device name and its first monitor.
            let named = unsafe { EnumDisplayDevicesW(device_name.as_ptr(), 0, &mut display, 0) };
            let name = if named != 0 {
                from_wide(&display.DeviceString)
            } else {
                device.trim_start_matches("\\\\.\\").to_string()
            };
            let rect = info.monitorInfo.rcMonitor;
            let width = f64::from(rect.right - rect.left);
            let height = f64::from(rect.bottom - rect.top);
            Some(WinScreen {
                info: ScreenInfo {
                    id: DisplayId::new(device),
                    name,
                    builtin: false,
                    main: info.monitorInfo.dwFlags & PRIMARY != 0,
                    size: (width / scale, height / scale),
                    scale,
                    headroom: 1.0,
                },
                rect,
            })
        })
        .collect()
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: every message goes to the default procedure: the windows are
    // click-through and never activate (their extended styles say so).
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

static CLASS: OnceLock<bool> = OnceLock::new();

fn register_class() -> bool {
    *CLASS.get_or_init(|| {
        let name = wide(CLASS_NAME);
        // SAFETY: a null name asks for this executable's own module.
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        // SAFETY: a filled class whose name outlives the call.
        unsafe { RegisterClassExW(&class) != 0 }
    })
}

/// One strip's window and where it sits, in physical pixels.
struct Strip {
    window: HWND,
    rect: RECT,
    excluded: bool,
}

impl Drop for Strip {
    fn drop(&mut self) {
        // SAFETY: a window this strip created and owns.
        unsafe {
            ShowWindow(self.window, SW_HIDE);
            DestroyWindow(self.window);
        }
    }
}

fn blend(lit: bool) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: if lit { 255 } else { 0 },
        AlphaFormat: AC_SRC_ALPHA as u8,
    }
}

impl Strip {
    fn create(rect: RECT) -> Result<Self, String> {
        if !register_class() {
            return Err("The ring light's window class was refused.".into());
        }
        let name = wide(CLASS_NAME);
        // SAFETY: the class above; no parent, menu or creation data.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err("The ring light's window was refused.".into());
        }
        // Before it ever shows: out of every capture.
        // SAFETY: the window just created.
        let excluded = unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) } != 0;
        Ok(Self {
            window,
            rect,
            excluded,
        })
    }

    /// The strip's pixels: the band's coverage in the look's colour,
    /// premultiplied, top-down BGRA, then shown (clear unless `lit`).
    fn draw(&self, screen: &WinScreen, band: f64, look: &Look, lit: bool) -> Result<(), String> {
        let width = self.rect.right - self.rect.left;
        let height = self.rect.bottom - self.rect.top;
        if width <= 0 || height <= 0 {
            // Never reached ([`strip_rects`] leaves empty strips out), but a
            // strip with nothing to draw must not keep its old picture.
            // SAFETY: a window this strip created and owns.
            unsafe { ShowWindow(self.window, SW_HIDE) };
            return Ok(());
        }
        let size = (
            f64::from(screen.rect.right - screen.rect.left),
            f64::from(screen.rect.bottom - screen.rect.top),
        );
        let origin = (
            f64::from(self.rect.left - screen.rect.left),
            f64::from(self.rect.top - screen.rect.top),
        );
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: GDI objects made and released here, in order; the bitmap's
        // bits are written only inside its own size.
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            let memory = CreateCompatibleDC(screen_dc);
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                memory,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(memory);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err("The ring light's bitmap was refused.".into());
            }
            let pixels =
                std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
            for row in 0..height {
                for column in 0..width {
                    let point = (
                        origin.0 + f64::from(column) + 0.5,
                        origin.1 + f64::from(row) + 0.5,
                    );
                    let alpha = band_coverage(point, size, band, look.edges) * look.brightness;
                    let at = ((row * width + column) * 4) as usize;
                    pixels[at] = (look.rgb[2] * alpha * 255.0).round() as u8;
                    pixels[at + 1] = (look.rgb[1] * alpha * 255.0).round() as u8;
                    pixels[at + 2] = (look.rgb[0] * alpha * 255.0).round() as u8;
                    pixels[at + 3] = (alpha * 255.0).round() as u8;
                }
            }
            let previous = SelectObject(memory, bitmap);
            let position = POINT {
                x: self.rect.left,
                y: self.rect.top,
            };
            let extent = SIZE {
                cx: width,
                cy: height,
            };
            let source = POINT { x: 0, y: 0 };
            let blend = blend(lit);
            let updated = UpdateLayeredWindow(
                self.window,
                screen_dc,
                &position,
                &extent,
                memory,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(memory, previous);
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            if updated == 0 {
                return Err("The ring light's window wasn't drawn.".into());
            }
            ShowWindow(self.window, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.window,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        Ok(())
    }

    /// Lit or clear, with the bitmap already handed over.
    fn set_lit(&self, lit: bool) {
        let blend = blend(lit);
        // SAFETY: the window's own layered bitmap stays; only the blend's
        // constant alpha changes (null source and size are allowed then).
        unsafe {
            UpdateLayeredWindow(
                self.window,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }
}

/// The strips for a screen, in physical pixels: the core's
/// [`coverage_strips`] (every lit pixel inside one, the rounded corners'
/// fade included), placed on the monitor. A strip with no pixels is left
/// out, so `show` drops its window rather than leaving the old picture on
/// screen (Neon review of #3133: the side strips at the widest band).
fn strip_rects(screen: RECT, band: f64, look: &Look) -> Vec<RECT> {
    let size = (
        f64::from(screen.right - screen.left),
        f64::from(screen.bottom - screen.top),
    );
    coverage_strips(size, band, look.edges)
        .into_iter()
        .map(|strip| {
            let rect = strip.rect;
            RECT {
                left: screen.left + rect.x.round() as i32,
                top: screen.top + rect.y.round() as i32,
                right: screen.left + (rect.x + rect.width).round() as i32,
                bottom: screen.top + (rect.y + rect.height).round() as i32,
            }
        })
        .filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
        .collect()
}

/// What the strips were drawn for: the screen, the look, the monitor's
/// rectangle and its scale (a resize, a DPI change or a rearrangement
/// draws them again; Neon review 4).
type Drawn = (DisplayId, Look, (i32, i32, i32, i32), f64);

pub struct WinPresenter {
    screens: Vec<WinScreen>,
    strips: Vec<Strip>,
    drawn: Option<Drawn>,
    lit: bool,
    fading: bool,
}

impl WinPresenter {
    pub fn new() -> Self {
        Self {
            screens: Vec::new(),
            strips: Vec::new(),
            drawn: None,
            lit: false,
            fading: false,
        }
    }
}

impl Presenter for WinPresenter {
    fn unavailable_reason(&self) -> Option<String> {
        None
    }

    fn refresh_screens(&mut self) {
        self.screens = read_screens();
    }

    fn screens(&self) -> Vec<ScreenInfo> {
        self.screens
            .iter()
            .map(|screen| screen.info.clone())
            .collect()
    }

    fn show(&mut self, display: &DisplayId, look: &Look, lit: bool) -> Result<(), String> {
        let screen = self
            .screens
            .iter()
            .find(|screen| &screen.info.id == display)
            .cloned()
            .ok_or_else(|| format!("The screen {display} is not connected."))?;
        self.fading = false;
        let rect = screen.rect;
        let wanted: Drawn = (
            display.clone(),
            *look,
            (rect.left, rect.top, rect.right, rect.bottom),
            screen.info.scale,
        );
        if self.drawn.as_ref() != Some(&wanted) || self.strips.is_empty() {
            let layout = band_layout(screen.info.size, screen.info.scale, look.width, look.edges);
            let band = f64::from(layout.band_pixels);
            let rects = strip_rects(screen.rect, band, look);
            // The windows there are drawn again in place (moved, resized and
            // filled by UpdateLayeredWindow); only a change in their number
            // makes or destroys one. A failure part way drops them all,
            // never a half-drawn set.
            let mut strips = std::mem::take(&mut self.strips);
            self.drawn = None;
            strips.truncate(rects.len());
            while strips.len() < rects.len() {
                strips.push(Strip::create(rects[strips.len()])?);
            }
            for (strip, rect) in strips.iter_mut().zip(&rects) {
                strip.rect = *rect;
                strip.draw(&screen, band, look, lit)?;
            }
            self.strips = strips;
            self.drawn = Some(wanted);
            self.lit = lit;
            return Ok(());
        }
        if self.lit != lit {
            for strip in &self.strips {
                strip.set_lit(lit);
            }
            self.lit = lit;
        }
        Ok(())
    }

    fn fade_out(&mut self) {
        self.fading = true;
        for strip in &self.strips {
            strip.set_lit(false);
        }
        self.lit = false;
    }

    fn finish_hide(&mut self) {
        if self.fading {
            self.strips.clear();
            self.drawn = None;
            self.fading = false;
        }
    }

    fn has_panel(&self) -> bool {
        !self.strips.is_empty()
    }

    /// Windows excludes the light itself; it has no window number in
    /// Videorc's filter.
    fn window_number(&self) -> Option<u32> {
        None
    }

    fn self_excluded(&self) -> Option<bool> {
        (!self.strips.is_empty()).then(|| self.strips.iter().all(|strip| strip.excluded))
    }

    fn read_back(&self) -> Value {
        let strips: Vec<Value> = self
            .strips
            .iter()
            .map(|strip| {
                let mut affinity = 0_u32;
                // SAFETY: a window this presenter owns.
                let (style, read) = unsafe {
                    (
                        GetWindowLongPtrW(strip.window, GWL_EXSTYLE),
                        GetWindowDisplayAffinity(strip.window, &mut affinity),
                    )
                };
                json!({
                    "rect": [strip.rect.left, strip.rect.top, strip.rect.right, strip.rect.bottom],
                    "exStyle": style,
                    "layered": style as u32 & WS_EX_LAYERED != 0,
                    "transparent": style as u32 & WS_EX_TRANSPARENT != 0,
                    "noActivate": style as u32 & WS_EX_NOACTIVATE != 0,
                    "topmost": style as u32 & WS_EX_TOPMOST != 0,
                    "excludedFromCapture": read != 0 && affinity == WDA_EXCLUDEFROMCAPTURE,
                })
            })
            .collect();
        json!({
            "strips": strips,
            "lit": self.lit,
            "screen": self.drawn.as_ref().map(|drawn| drawn.0.as_str()),
        })
    }
}

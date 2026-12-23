//! The Windows outline (plan 283): one layered popup per spot, exactly over
//! what the camera covers, as the ring light's strips (`ring_light/windows.rs`).
//!
//! - **Window:** `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
//!   WS_EX_TOOLWINDOW | WS_EX_TOPMOST`: click-through, never focused, off the
//!   taskbar and Alt-Tab.
//! - **Out of every capture:** `SetWindowDisplayAffinity(WDA_EXCLUDEFROM
//!   CAPTURE)` before it first shows. A window the system won't hide is
//!   destroyed unseen.
//! - **Place:** the backend's rectangles are physical pixels of the virtual
//!   screen, and so are this process's window coordinates (it is per-monitor
//!   DPI aware): scaling and monitors left of or above the main one need no
//!   arithmetic here. A monitor's DPI only sets how thick the lines are.
//! - **Draw:** one premultiplied bitmap from the core, handed over once with
//!   `UpdateLayeredWindow`; lit or clear is the blend's alpha alone.

use std::ffi::c_void;
use std::sync::OnceLock;

use serde_json::{Value, json};
use videorc_app_core::blind_spots::model::WindowView;
use videorc_app_core::blind_spots::{BlindSpot, outline, raster};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    MONITOR_DEFAULTTONEAREST, MonitorFromRect, ReleaseDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowDisplayAffinity,
    GetWindowLongPtrW, HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{Presenter, Style};

const CLASS_NAME: &str = "VideorcBlindSpots";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // SAFETY: the system's own arguments, handed to its default.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn register_class() -> bool {
    static CLASS: OnceLock<bool> = OnceLock::new();
    *CLASS.get_or_init(|| {
        let name = wide(CLASS_NAME);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            // SAFETY: a null name asks for this executable's own module.
            hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        // SAFETY: a filled class whose name outlives the call.
        unsafe { RegisterClassExW(&class) != 0 }
    })
}

/// The whole pixels a spot's covered part touches.
fn pixels_of(spot: &BlindSpot) -> RECT {
    let covered = spot.covered;
    RECT {
        left: covered.x.floor() as i32,
        top: covered.y.floor() as i32,
        right: (covered.x + covered.width).ceil() as i32,
        bottom: (covered.y + covered.height).ceil() as i32,
    }
}

fn scale_at(rect: &RECT) -> f64 {
    let (mut x, mut y) = (96_u32, 96_u32);
    // SAFETY: a rectangle, the nearest monitor to it, and two out values.
    let read = unsafe {
        let monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    if read == 0 && x > 0 {
        f64::from(x) / 96.0
    } else {
        1.0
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

struct Popup {
    window: HWND,
    drawn: Option<(BlindSpot, Style, f64)>,
    lit: bool,
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: a window this popup created and owns.
        unsafe {
            ShowWindow(self.window, SW_HIDE);
            DestroyWindow(self.window);
        }
    }
}

impl Popup {
    /// A window no capture sees, not yet shown; an error when the system
    /// won't hide it.
    fn create(hide: bool) -> Result<Self, String> {
        if !register_class() {
            return Err("The outline's window class was refused.".into());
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
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err("The outline's window was refused.".into());
        }
        let popup = Self {
            window,
            drawn: None,
            lit: false,
        };
        // SAFETY: the window just created. Dropped, so destroyed, on failure.
        if hide && unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) } == 0 {
            return Err("Windows didn't hide the outline from recordings.".into());
        }
        // Asked back, not taken on trust: a second camera's window is made
        // while the first is lit, and shows lit at once.
        if hide && !popup.hidden() {
            return Err("Windows says the outline isn't hidden from recordings.".into());
        }
        Ok(popup)
    }

    fn hidden(&self) -> bool {
        let mut affinity = 0_u32;
        // SAFETY: a window this popup owns, and an out value.
        let read = unsafe { GetWindowDisplayAffinity(self.window, &mut affinity) };
        read != 0 && affinity == WDA_EXCLUDEFROMCAPTURE
    }

    fn show(&mut self, spot: &BlindSpot, style: Style, lit: bool) -> Result<(), String> {
        let rect = pixels_of(spot);
        let scale = scale_at(&rect);
        let wanted = (*spot, style, scale);
        if self.drawn.as_ref() != Some(&wanted) {
            self.draw(spot, style, rect, scale, lit)?;
            self.drawn = Some(wanted);
        } else if self.lit != lit {
            self.set_lit(lit)?;
        }
        self.lit = lit;
        Ok(())
    }

    fn draw(
        &self,
        spot: &BlindSpot,
        style: Style,
        rect: RECT,
        scale: f64,
        lit: bool,
    ) -> Result<(), String> {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        if width <= 0 || height <= 0 {
            return Err("The outline has no size.".into());
        }
        let picture = match style {
            Style::Outline => raster::draw(
                &outline::outline(spot, scale),
                (f64::from(rect.left), f64::from(rect.top)),
                (width as u32, height as u32),
                scale,
            ),
            Style::Marker(rgb) => {
                let [red, green, blue] = rgb.map(|channel| (channel * 255.0).round() as u8);
                [blue, green, red, 255].repeat(width as usize * height as usize)
            }
        };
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
        // SAFETY: GDI objects made and released here, in order; the bitmap
        // holds exactly `picture`'s bytes (32 bits a pixel, no padding).
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let memory = CreateCompatibleDC(screen);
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
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(memory);
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("The outline's bitmap was refused.".into());
            }
            std::ptr::copy_nonoverlapping(picture.as_ptr(), bits.cast::<u8>(), picture.len());
            let previous = SelectObject(memory, bitmap);
            let position = POINT {
                x: rect.left,
                y: rect.top,
            };
            let extent = SIZE {
                cx: width,
                cy: height,
            };
            let source = POINT { x: 0, y: 0 };
            let updated = UpdateLayeredWindow(
                self.window,
                screen,
                &position,
                &extent,
                memory,
                &source,
                0,
                &blend(lit),
                ULW_ALPHA,
            );
            SelectObject(memory, previous);
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
            if updated == 0 {
                return Err("The outline's window wasn't drawn.".into());
            }
            ShowWindow(self.window, SW_SHOWNOACTIVATE);
        }
        self.raise();
        Ok(())
    }

    fn set_lit(&self, lit: bool) -> Result<(), String> {
        // SAFETY: the window's own bitmap stays; only the blend's constant
        // alpha changes (null source and size are allowed then).
        let updated = unsafe {
            UpdateLayeredWindow(
                self.window,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &blend(lit),
                ULW_ALPHA,
            )
        };
        if updated == 0 {
            // The caller closes every window: one that may still be lit goes.
            return Err("The outline's window didn't change.".into());
        }
        if lit {
            self.raise();
        }
        Ok(())
    }

    /// Over the other topmost windows: one may have come up while this was
    /// clear.
    fn raise(&self) {
        // SAFETY: a window this popup owns; its place and size stay.
        unsafe {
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
    }
}

pub struct WinPresenter {
    popups: Vec<Popup>,
    /// False only in the capture check's negative control.
    hide: bool,
}

impl WinPresenter {
    pub fn new(hide: bool) -> Self {
        Self {
            popups: Vec::new(),
            hide,
        }
    }
}

impl Presenter for WinPresenter {
    fn show(&mut self, spots: &[BlindSpot], style: Style, lit: bool) -> Result<(), String> {
        // A window is cheap here (nothing has to learn of it), so the ones
        // with no spot go.
        self.popups.truncate(spots.len());
        while self.popups.len() < spots.len() {
            self.popups.push(Popup::create(self.hide)?);
        }
        for (popup, spot) in self.popups.iter_mut().zip(spots) {
            popup.show(spot, style, lit)?;
        }
        Ok(())
    }

    fn close(&mut self) {
        self.popups.clear();
    }

    fn window(&self) -> WindowView {
        WindowView {
            number: None,
            hidden_by_system: !self.popups.is_empty() && self.popups.iter().all(Popup::hidden),
        }
    }

    fn read_back(&self) -> Value {
        self.popups
            .iter()
            .map(|popup| {
                // SAFETY: a window this popup owns.
                let style = unsafe { GetWindowLongPtrW(popup.window, GWL_EXSTYLE) } as u32;
                let rect = popup.drawn.as_ref().map(|(spot, ..)| pixels_of(spot));
                json!({
                    "rect": rect.map(|rect| [rect.left, rect.top, rect.right, rect.bottom]),
                    "scale": popup.drawn.as_ref().map(|(.., scale)| *scale),
                    "lit": popup.lit,
                    "layered": style & WS_EX_LAYERED != 0,
                    "transparent": style & WS_EX_TRANSPARENT != 0,
                    "noActivate": style & WS_EX_NOACTIVATE != 0,
                    "topmost": style & WS_EX_TOPMOST != 0,
                    "hiddenFromCapture": popup.hidden(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::blind_spots::{BlindSpotRect, BlindSpotShape};

    fn spot(x: f64, y: f64, width: f64, height: f64) -> BlindSpot {
        let rect = BlindSpotRect {
            x,
            y,
            width,
            height,
        };
        BlindSpot {
            frame: rect,
            covered: rect,
            shape: BlindSpotShape::Rectangle,
        }
    }

    /// A monitor left of and above the main one has negative coordinates.
    #[test]
    fn a_spots_pixels_are_whole_and_hold_all_of_it() {
        let rect = pixels_of(&spot(-1919.6, -300.4, 480.2, 270.0));
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (-1920, -301, -1439, -30)
        );
    }

    /// Real windows, off every screen, and read back from the system.
    #[test]
    fn a_window_is_hidden_click_through_and_never_focused() {
        let mut presenter = WinPresenter::new(true);
        let spots = [
            spot(-32000.0, -32000.0, 60.0, 40.0),
            spot(-31000.0, -32000.0, 60.0, 40.0),
        ];
        assert!(!presenter.window().hidden_by_system, "no window yet");
        presenter
            .show(&spots, Style::Outline, false)
            .expect("shown");
        assert!(presenter.window().hidden_by_system);
        presenter.show(&spots, Style::Outline, true).expect("lit");
        let windows = presenter.read_back();
        for window in windows.as_array().expect("windows") {
            for key in [
                "lit",
                "layered",
                "transparent",
                "noActivate",
                "topmost",
                "hiddenFromCapture",
            ] {
                assert_eq!(window[key], json!(true), "{key} in {window}");
            }
        }
        presenter.show(&spots[..1], Style::Outline, true).unwrap();
        assert_eq!(presenter.popups.len(), 1);
        presenter.close();
        assert!(!presenter.window().hidden_by_system);
        // The control's window is one a capture sees, and says so.
        let mut control = WinPresenter::new(false);
        control.show(&spots, Style::Outline, false).unwrap();
        assert!(!control.window().hidden_by_system);
    }
}

//! The smokes' window picture on Windows (`capture-page`, plan 260 gap 3):
//! one window's client area, as the window draws it, through `PrintWindow`
//! with `PW_RENDERFULLCONTENT` (GPUI draws through DirectComposition, which a
//! plain `WM_PRINT` would miss). macOS takes the same picture with
//! `screencapture -l`. A window hidden from capture
//! (`WDA_EXCLUDEFROMCAPTURE`) comes back black here too, which is the point
//! of hiding it; the smokes turn the protection off before they shoot it.

use gpui::Window;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindow};

use super::super::OsResult;

/// `PW_RENDERFULLCONTENT`: Windows 8.1 and later; windows-sys has no name for it.
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;

/// The window's `HWND` as a number a capture can carry off the UI thread.
pub fn capture_handle(window: &Window) -> OsResult<u64> {
    super::hwnd(window).map(|hwnd| hwnd as usize as u64)
}

/// A window's client area: its size in physical pixels and its pixels as
/// RGBA, top row first, every pixel opaque.
pub struct ClientPicture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Takes `handle`'s client area. Runs off the UI thread: `PrintWindow` asks
/// the window's own thread to draw, so that thread has to be free.
pub fn capture_client(handle: u64) -> OsResult<ClientPicture> {
    let hwnd = handle as usize as HWND;
    // SAFETY: a plain query on a handle value; a stale one answers false.
    if unsafe { IsWindow(hwnd) } == 0 {
        return Err("capture-page: the window is gone.".into());
    }
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `client` is a valid RECT for the call to fill.
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return Err(format!(
            "GetClientRect: {}",
            std::io::Error::last_os_error()
        ));
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if width <= 0 || height <= 0 {
        return Err(format!(
            "capture-page: the window's client area is {width}×{height} (minimized?)."
        ));
    }

    // SAFETY: every GDI object made below is released on every path by `Gdi`.
    let mut gdi = unsafe { Gdi::new(hwnd, width, height)? };
    // SAFETY: the memory DC holds a bitmap of the client area's size.
    if unsafe { PrintWindow(hwnd, gdi.memory, PW_CLIENTONLY | PW_RENDERFULLCONTENT) } == 0 {
        return Err(format!("PrintWindow: {}", std::io::Error::last_os_error()));
    }

    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        // Negative: rows top first.
        biHeight: -height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { std::mem::zeroed() }
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // GetDIBits wants a bitmap that no DC has selected.
    gdi.deselect()?;
    // SAFETY: `pixels` holds `height` rows of 32-bit pixels, as `info` says,
    // and the bitmap is no longer selected into `gdi.memory`.
    let rows = unsafe {
        GetDIBits(
            gdi.memory,
            gdi.bitmap,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if rows != height {
        return Err(format!(
            "GetDIBits read {rows} of {height} rows: {}",
            std::io::Error::last_os_error()
        ));
    }
    bgra_to_opaque_rgba(&mut pixels);
    Ok(ClientPicture {
        width: width as u32,
        height: height as u32,
        rgba: pixels,
    })
}

/// GDI's BGRA, whose alpha byte is undefined, to opaque RGBA in place.
fn bgra_to_opaque_rgba(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 0xff;
    }
}

/// The screen DC, a memory DC and a bitmap selected into it, released in
/// reverse order on drop.
struct Gdi {
    hwnd: HWND,
    screen: windows_sys::Win32::Graphics::Gdi::HDC,
    memory: windows_sys::Win32::Graphics::Gdi::HDC,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    /// The memory DC's own bitmap while ours is selected; `None` once
    /// `deselect` put it back.
    previous: Option<HGDIOBJ>,
}

/// `SelectObject`'s failure: NULL, or `HGDI_ERROR` (all bits set).
fn select_failed(answer: HGDIOBJ) -> bool {
    answer.is_null() || answer as isize == -1
}

impl Gdi {
    /// # Safety
    /// `hwnd` must be a window handle; the objects live until drop.
    unsafe fn new(hwnd: HWND, width: i32, height: i32) -> OsResult<Self> {
        let screen = unsafe { GetDC(hwnd) };
        if screen.is_null() {
            return Err("GetDC failed".into());
        }
        let memory = unsafe { CreateCompatibleDC(screen) };
        if memory.is_null() {
            unsafe { ReleaseDC(hwnd, screen) };
            return Err("CreateCompatibleDC failed".into());
        }
        let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
        if bitmap.is_null() {
            unsafe {
                DeleteDC(memory);
                ReleaseDC(hwnd, screen);
            }
            return Err("CreateCompatibleBitmap failed".into());
        }
        let previous = unsafe { SelectObject(memory, bitmap) };
        if select_failed(previous) {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(memory);
                ReleaseDC(hwnd, screen);
            }
            return Err("SelectObject(bitmap) failed".into());
        }
        Ok(Self {
            hwnd,
            screen,
            memory,
            bitmap,
            previous: Some(previous),
        })
    }

    /// Puts the memory DC's own bitmap back, so ours can be read.
    fn deselect(&mut self) -> OsResult<()> {
        let Some(previous) = self.previous.take() else {
            return Ok(());
        };
        // SAFETY: `previous` came from the memory DC in `new`.
        if select_failed(unsafe { SelectObject(self.memory, previous) }) {
            self.previous = Some(previous);
            return Err("SelectObject(previous) failed".into());
        }
        Ok(())
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: the objects were made in `new` and are released once, in
        // reverse order; the bitmap is deselected before it is deleted.
        unsafe {
            if let Some(previous) = self.previous.take() {
                SelectObject(self.memory, previous);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.memory);
            ReleaseDC(self.hwnd, self.screen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{bgra_to_opaque_rgba, select_failed};

    #[test]
    fn gdi_pixels_become_opaque_rgba() {
        let mut pixels = vec![0x10, 0x20, 0x30, 0x00, 0xaa, 0xbb, 0xcc, 0x7f];
        bgra_to_opaque_rgba(&mut pixels);
        assert_eq!(pixels, vec![0x30, 0x20, 0x10, 0xff, 0xcc, 0xbb, 0xaa, 0xff]);
    }

    #[test]
    fn select_object_failures_are_null_and_hgdi_error() {
        assert!(select_failed(std::ptr::null_mut()));
        assert!(select_failed(-1isize as _));
        assert!(!select_failed(0x1234usize as _));
    }

    /// Real GDI objects: `deselect` puts the memory DC's own bitmap back
    /// once, and `Drop` then has nothing left to re-select.
    #[test]
    fn deselect_puts_the_dc_bitmap_back_once() {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        // SAFETY: the desktop window always exists.
        let desktop = unsafe { GetDesktopWindow() };
        // SAFETY: a real window handle; the objects drop at the end.
        let mut gdi = unsafe { super::Gdi::new(desktop, 4, 4) }.expect("GDI objects");
        assert!(gdi.previous.is_some());
        gdi.deselect().expect("first deselect");
        assert!(gdi.previous.is_none());
        gdi.deselect().expect("a second deselect does nothing");
    }
}

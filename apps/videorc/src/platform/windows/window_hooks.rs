//! Messages gpui-pre-windows leaves to `DefWindowProcW` that Videorc answers
//! itself, on GPUI's own windows (gaps L3 and M8):
//!
//! - **`WM_SIZING`** on the floating Preview: a drag-resize keeps its content
//!   at the output's aspect, as Electron's `setAspectRatio` does
//!   ([`lock_aspect`], `aspect_sizing_edges`).
//! - **`WM_QUERYENDSESSION`** on the main window: while a livestream is on air
//!   a sign-out, shutdown or restart waits. The window carries
//!   [`SESSION_END_BLOCK_REASON`] (`ShutdownBlockReasonCreate`), so Windows
//!   shows its "Videorc is preventing you from signing out" screen with it,
//!   and the app puts its End livestream question up behind that screen
//!   ([`hold_session_end`], [`set_on_air`]). GPUI's hidden platform window
//!   answers yes to the query and quits on `WM_ENDSESSION`, so a "Sign out
//!   anyway" still quits as it always did.
//!
//! The hook replaces the window's procedure (`GWLP_WNDPROC`) with
//! [`hooked`], which answers these messages and hands every other message,
//! and these too where it doesn't answer, to GPUI's procedure. GPUI keeps
//! its own state under `GWLP_USERDATA`, which the hook never touches. Each
//! window's hook lives on the UI thread that owns the window (a window's
//! procedure only runs there, and `ShutdownBlockReasonCreate` must be called
//! there) and goes, with GPUI's procedure put back, at `WM_NCDESTROY`.
//!
//! The query handler never touches GPUI: Windows asks while GPUI may be in
//! the middle of an update. It reads the on-air flag and calls the app's
//! `ask`, which only sends on a channel the app reads on its next turn.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui::Window;
use videorc_app_core::desktop::exit_guard::SESSION_END_BLOCK_REASON;
use videorc_app_core::desktop::window_frames::{Edges, SizingEdge, aspect_sizing_edges};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, GetClientRect, GetWindowRect, SetWindowLongPtrW,
    WM_NCDESTROY, WM_QUERYENDSESSION, WM_SIZING, WNDPROC,
};

use super::{hwnd, wide};
use crate::platform::OsResult;

/// The floating Preview's content: `ratio` (width / height), no smaller
/// than `min` points.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AspectLock {
    ratio: f64,
    min: (f64, f64),
}

/// One hooked window: GPUI's procedure and what the hook answers.
#[derive(Clone, Copy)]
struct Hook {
    /// GPUI's window procedure, as `SetWindowLongPtrW` handed it back.
    previous: isize,
    aspect: Option<AspectLock>,
    /// The main window: it holds a sign-out while on air.
    holds_session_end: bool,
}

thread_local! {
    /// The hooked windows on this UI thread, by `HWND`.
    static HOOKS: RefCell<HashMap<isize, Hook>> = RefCell::new(HashMap::new());
    /// A livestream is on air (the main window's block reason is set).
    static ON_AIR: Cell<bool> = const { Cell::new(false) };
    /// The main window, once it holds the session end.
    static SESSION_WINDOW: Cell<Option<isize>> = const { Cell::new(None) };
    /// Puts the End livestream question up: sends to the app, never touches GPUI.
    static ASK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Hooks `window` (once) and lets `change` edit what the hook answers.
fn with_hook(window: HWND, change: impl FnOnce(&mut Hook)) -> OsResult<()> {
    let key = window as isize;
    if HOOKS.with(|hooks| hooks.borrow().contains_key(&key)) {
        HOOKS.with(|hooks| {
            if let Some(hook) = hooks.borrow_mut().get_mut(&key) {
                change(hook);
            }
        });
        return Ok(());
    }
    // SAFETY: a live window on this thread; `hooked` has a window
    // procedure's signature and calls the procedure it replaces.
    let previous = unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, hooked as *const () as isize) };
    if previous == 0 {
        return Err(format!(
            "SetWindowLongPtrW(GWLP_WNDPROC): {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut hook = Hook {
        previous,
        aspect: None,
        holds_session_end: false,
    };
    change(&mut hook);
    HOOKS.with(|hooks| hooks.borrow_mut().insert(key, hook));
    Ok(())
}

/// The procedure GPUI's window had.
fn previous_procedure(previous: isize) -> WNDPROC {
    // SAFETY: `previous` is what `SetWindowLongPtrW(GWLP_WNDPROC)` returned:
    // a window procedure (or a handle `CallWindowProcW` resolves), never 0.
    unsafe { std::mem::transmute::<isize, WNDPROC>(previous) }
}

unsafe extern "system" fn hooked(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Copied out: GPUI's procedure below may hook or unhook windows.
    let Some(hook) = HOOKS.with(|hooks| hooks.borrow().get(&(window as isize)).copied()) else {
        // Never hooked here (cannot happen: the hook is set with the entry).
        // SAFETY: the default procedure, on this thread's window.
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    };
    let previous = previous_procedure(hook.previous);
    match message {
        WM_SIZING => {
            if let Some(lock) = hook.aspect
                && let Some(edge) = SizingEdge::from_wmsz(wparam)
                && lparam != 0
            {
                // SAFETY: `WM_SIZING`'s lParam is the drag's RECT, ours to
                // change until the procedure returns.
                let rect = unsafe { &mut *(lparam as *mut RECT) };
                conform_sizing(window, edge, rect, lock);
                // SAFETY: GPUI's procedure, on its own window and thread.
                unsafe { CallWindowProcW(previous, window, message, wparam, lparam) };
                return 1;
            }
        }
        WM_QUERYENDSESSION if hook.holds_session_end => {
            if let Some(answer) = query_end_session() {
                return answer;
            }
        }
        WM_NCDESTROY => {
            HOOKS.with(|hooks| hooks.borrow_mut().remove(&(window as isize)));
            if SESSION_WINDOW.get() == Some(window as isize) {
                SESSION_WINDOW.set(None);
            }
            // SAFETY: puts GPUI's procedure back on its own window.
            unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, hook.previous) };
        }
        _ => {}
    }
    // SAFETY: GPUI's procedure, on its own window and thread.
    unsafe { CallWindowProcW(previous, window, message, wparam, lparam) }
}

/// `WM_SIZING`: the drag's RECT conformed to the lock. The frame around the
/// content (title bar, borders) is measured from the window as it is now.
fn conform_sizing(window: HWND, edge: SizingEdge, rect: &mut RECT, lock: AspectLock) {
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SAFETY: a live window on this thread; both RECTs are ours.
    let measured = unsafe {
        GetWindowRect(window, &mut outer) != 0 && GetClientRect(window, &mut client) != 0
    };
    if !measured {
        return;
    }
    let chrome = (
        (outer.right - outer.left) - (client.right - client.left),
        (outer.bottom - outer.top) - (client.bottom - client.top),
    );
    // SAFETY: a live window; 0 only for an invalid one.
    let dpi = unsafe { GetDpiForWindow(window) };
    let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
    let min = (
        (lock.min.0 * scale).round() as i32,
        (lock.min.1 * scale).round() as i32,
    );
    let conformed = aspect_sizing_edges(
        edge,
        Edges {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        },
        chrome,
        lock.ratio,
        min,
    );
    rect.left = conformed.left;
    rect.top = conformed.top;
    rect.right = conformed.right;
    rect.bottom = conformed.bottom;
}

/// `WM_QUERYENDSESSION` on the main window: `Some(0)` (wait) while on air,
/// with the question asked; `None` lets GPUI's procedure answer (yes).
fn query_end_session() -> Option<LRESULT> {
    if !ON_AIR.get() {
        return None;
    }
    ASK.with(|ask| {
        if let Some(ask) = ask.borrow().as_ref() {
            ask();
        }
    });
    Some(0)
}

/// Electron's `setAspectRatio` and `setMinimumSize` for the floating Preview
/// (`Platform::lock_content_aspect`): its drag-resizes keep the content at
/// `aspect` (width, height), never smaller than `min` points. An aspect of
/// zero unlocks it.
pub fn lock_aspect(window: &Window, aspect: (f64, f64), min: (f64, f64)) -> OsResult<()> {
    let ratio = aspect.0 / aspect.1;
    let lock = (ratio.is_finite() && ratio > 0.0).then_some(AspectLock { ratio, min });
    lock_aspect_hwnd(hwnd(window)?, lock)
}

fn lock_aspect_hwnd(window: HWND, lock: Option<AspectLock>) -> OsResult<()> {
    with_hook(window, |hook| hook.aspect = lock)
}

/// The main window holds a sign-out, shutdown or restart while on air
/// ([`set_on_air`]); `ask` puts the End livestream question up. Call on the
/// UI thread, once the main window is open.
pub fn hold_session_end(window: &Window, ask: Box<dyn Fn()>) -> OsResult<()> {
    hold_session_end_hwnd(hwnd(window)?, ask)
}

fn hold_session_end_hwnd(window: HWND, ask: Box<dyn Fn()>) -> OsResult<()> {
    with_hook(window, |hook| hook.holds_session_end = true)?;
    ASK.with(|slot| *slot.borrow_mut() = Some(ask));
    SESSION_WINDOW.set(Some(window as isize));
    // A livestream already on air when the window opened.
    if ON_AIR.get() {
        set_block_reason(window, true)?;
    }
    Ok(())
}

/// A livestream went on air or left it: the main window carries the block
/// reason Windows shows, or no longer does. Call on the UI thread.
pub fn set_on_air(on_air: bool) -> OsResult<()> {
    if ON_AIR.replace(on_air) == on_air {
        return Ok(());
    }
    match SESSION_WINDOW.get() {
        Some(window) => set_block_reason(window as HWND, on_air),
        None => Ok(()),
    }
}

fn set_block_reason(window: HWND, on_air: bool) -> OsResult<()> {
    let ok = if on_air {
        let reason = wide(SESSION_END_BLOCK_REASON);
        // SAFETY: this thread's window; `reason` is NUL-terminated UTF-16
        // that outlives the call (Windows copies it).
        unsafe { ShutdownBlockReasonCreate(window, reason.as_ptr()) }
    } else {
        // SAFETY: this thread's window.
        unsafe { ShutdownBlockReasonDestroy(window) }
    };
    if ok == 0 {
        return Err(format!(
            "ShutdownBlockReason{}: {}",
            if on_air { "Create" } else { "Destroy" },
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use windows_sys::Win32::System::Shutdown::ShutdownBlockReasonQuery;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ENDSESSION_LOGOFF, SWP_NOMOVE, SWP_NOZORDER, SendMessageW,
        SetWindowPos, WMSZ_BOTTOM, WMSZ_RIGHT, WS_OVERLAPPEDWINDOW,
    };

    use super::*;

    /// A real top-level window of a system class, never shown, on this
    /// test's thread (each test thread has its own hooks).
    struct TestWindow(HWND);

    impl TestWindow {
        fn new() -> Self {
            let class = wide("STATIC");
            let title = wide("Videorc hook test");
            // SAFETY: a system class; no parent, menu or creation data.
            let window = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    100,
                    100,
                    800,
                    500,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
            Self(window)
        }

        fn chrome(&self) -> (i32, i32) {
            let mut outer = RECT::default();
            let mut client = RECT::default();
            // SAFETY: this test's live window.
            unsafe {
                GetWindowRect(self.0, &mut outer);
                GetClientRect(self.0, &mut client);
            }
            (
                (outer.right - outer.left) - (client.right - client.left),
                (outer.bottom - outer.top) - (client.bottom - client.top),
            )
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: this test's window, destroyed on its own thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    fn query(window: HWND) -> LRESULT {
        // SAFETY: this test's window, on its own thread.
        unsafe { SendMessageW(window, WM_QUERYENDSESSION, 0, ENDSESSION_LOGOFF as LPARAM) }
    }

    fn block_reason(window: HWND) -> Option<String> {
        let mut buffer = [0u16; 256];
        let mut length = buffer.len() as u32;
        // SAFETY: this test's window; the buffer and its length are ours.
        let ok = unsafe { ShutdownBlockReasonQuery(window, buffer.as_mut_ptr(), &mut length) };
        (ok != 0).then(|| {
            let end = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
            String::from_utf16_lossy(&buffer[..end])
        })
    }

    /// Gap M8: on air, a sign-out waits, Windows has the reason to show and
    /// the question goes up; off air, the window says yes as before.
    #[test]
    fn a_sign_out_waits_while_on_air_with_the_reason_and_the_question() {
        let window = TestWindow::new();
        let asked = Rc::new(Cell::new(0));
        let counter = asked.clone();
        hold_session_end_hwnd(window.0, Box::new(move || counter.set(counter.get() + 1)))
            .expect("the main window holds the session end");

        // Off air: Windows' answer (the system class says yes).
        assert_ne!(query(window.0), 0);
        assert_eq!(asked.get(), 0);
        assert_eq!(block_reason(window.0), None);

        set_on_air(true).expect("the reason is set");
        assert_eq!(query(window.0), 0, "a sign-out waits");
        assert_eq!(asked.get(), 1, "the End livestream question goes up");
        assert_eq!(
            block_reason(window.0).as_deref(),
            Some(SESSION_END_BLOCK_REASON)
        );

        set_on_air(false).expect("the reason is cleared");
        assert_ne!(query(window.0), 0, "off air again: a sign-out goes");
        assert_eq!(asked.get(), 1);
        assert_eq!(block_reason(window.0), None);
    }

    /// Gap L3: a drag-resize of a locked window keeps its content at the
    /// aspect; unlocked, the drag stands.
    #[test]
    fn a_drag_resize_keeps_the_locked_aspect() {
        let window = TestWindow::new();
        let chrome = window.chrome();
        // SAFETY: this test's window; a content size the drags start from.
        unsafe {
            SetWindowPos(
                window.0,
                std::ptr::null_mut(),
                0,
                0,
                960 + chrome.0,
                540 + chrome.1,
                SWP_NOMOVE | SWP_NOZORDER,
            )
        };
        let content = |rect: &RECT| {
            (
                rect.right - rect.left - chrome.0,
                rect.bottom - rect.top - chrome.1,
            )
        };
        let drag = |edge: u32, width: i32, height: i32| {
            let mut rect = RECT {
                left: 100,
                top: 100,
                right: 100 + width + chrome.0,
                bottom: 100 + height + chrome.1,
            };
            // SAFETY: this test's window; the RECT outlives the call.
            let answer = unsafe {
                SendMessageW(
                    window.0,
                    WM_SIZING,
                    edge as WPARAM,
                    &mut rect as *mut RECT as LPARAM,
                )
            };
            (answer, rect)
        };

        let lock = Some(AspectLock {
            ratio: 1080.0 / 1920.0,
            min: (320.0, 569.0),
        });
        lock_aspect_hwnd(window.0, lock).expect("the aspect locks");
        // A vertical preset: the right edge pulled out makes a taller window.
        let (answer, rect) = drag(WMSZ_RIGHT, 540, 540);
        assert_eq!(answer, 1);
        assert_eq!(content(&rect), (540, 960));
        assert_eq!(
            (rect.left, rect.top),
            (100, 100),
            "the dragged edge alone moves"
        );
        // Never smaller than the least size (at 96 DPI; scaled otherwise).
        // SAFETY: this test's window.
        let scale = f64::from(unsafe { GetDpiForWindow(window.0) }) / 96.0;
        let (_, rect) = drag(WMSZ_BOTTOM, 100, 100);
        assert_eq!(content(&rect).1, (569.0 * scale).round() as i32);

        // Unlocked: the drag stands.
        lock_aspect_hwnd(window.0, None).expect("the aspect unlocks");
        let (_, rect) = drag(WMSZ_RIGHT, 700, 300);
        assert_eq!(content(&rect), (700, 300));
    }
}

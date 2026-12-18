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
//!   anyway" still quits as it always did. Cancel on Windows' screen sends
//!   `WM_ENDSESSION(FALSE)`: the app withdraws the question the sign-out
//!   raised ([`SessionEnd::Cancelled`]).
//!
//!   B8: Windows ends the backend and its FFmpeg (they own no window) about
//!   100 ms before it asks the main window, on air or not. So every query
//!   and the answer that follows it go to the app ([`SessionEnd::Query`],
//!   [`SessionEnd::End`]), which holds the backend's restarts until Windows
//!   answers (`videorc_app_core::session_end`).
//!
//! Beside the hook, [`content_room`] and [`content_resize`] are the floating
//! Preview's `Platform::content_room` / `content_resize` (gap L3): measured
//! from the window's real frame (`GetWindowRect` less its client area) and
//! its monitor's work area, and the resized window is moved back inside the
//! work area, as macOS's is.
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
use videorc_app_core::desktop::window_frames::{
    Edges, FrameChrome, SizingEdge, aspect_sizing_edges, place_content_in_work_area,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, GetClientRect, GetWindowRect, SWP_NOACTIVATE,
    SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_ENDSESSION, WM_NCDESTROY, WM_QUERYENDSESSION,
    WM_SIZING, WNDPROC,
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

/// What the main window's hook tells the app about a session end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// B8: Windows asks whether the session may end (every query, on air
    /// or not): the backend's restarts wait for the answer.
    Query,
    /// B8: Windows' answer to that query: `ending` false when the sign-out
    /// was called off (Cancel on its screen, or another app refused).
    End { ending: bool },
    /// Windows asked while on air: the sign-out waits; put the question up.
    Asked,
    /// The person pressed Cancel on Windows' screen after the question went
    /// up: withdraw it.
    Cancelled,
}

/// Tells the app about a session end ([`hold_session_end`]).
pub type SessionEndNotify = Box<dyn Fn(SessionEnd)>;

thread_local! {
    /// The hooked windows on this UI thread, by `HWND`.
    static HOOKS: RefCell<HashMap<isize, Hook>> = RefCell::new(HashMap::new());
    /// A livestream is on air: a sign-out waits.
    static ON_AIR: Cell<bool> = const { Cell::new(false) };
    /// The main window carries the block reason now. Kept apart from
    /// [`ON_AIR`], so a refused `ShutdownBlockReasonCreate` is tried again
    /// (at the next change and at Windows' query) and never blocks the wait.
    static REASON_SET: Cell<bool> = const { Cell::new(false) };
    /// The question went up for this session end (a cancel withdraws it).
    static ASKED: Cell<bool> = const { Cell::new(false) };
    /// B8: Windows asked; its `WM_ENDSESSION` answer is passed on once.
    static QUERIED: Cell<bool> = const { Cell::new(false) };
    /// The main window, once it holds the session end.
    static SESSION_WINDOW: Cell<Option<isize>> = const { Cell::new(None) };
    /// Tells the app: sends on a channel, never touches GPUI.
    static NOTIFY: RefCell<Option<SessionEndNotify>> = const { RefCell::new(None) };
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
            QUERIED.set(true);
            notify(SessionEnd::Query);
            if let Some(answer) = query_end_session() {
                return answer;
            }
        }
        WM_ENDSESSION if hook.holds_session_end => {
            if QUERIED.replace(false) {
                notify(SessionEnd::End {
                    ending: wparam != 0,
                });
            }
            // The session end was cancelled (Cancel on Windows' screen).
            if wparam == 0 && ASKED.replace(false) {
                notify(SessionEnd::Cancelled);
            }
        }
        WM_NCDESTROY => {
            HOOKS.with(|hooks| hooks.borrow_mut().remove(&(window as isize)));
            if SESSION_WINDOW.get() == Some(window as isize) {
                SESSION_WINDOW.set(None);
                REASON_SET.set(false);
                ASKED.set(false);
                QUERIED.set(false);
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
/// with the reason set (tried again if it was refused before) and the
/// question asked; `None` lets GPUI's procedure answer (yes).
fn query_end_session() -> Option<LRESULT> {
    if !ON_AIR.get() {
        return None;
    }
    if let Err(error) = sync_reason() {
        eprintln!("[videorc-app] the sign-out screen has no reason: {error}");
    }
    ASKED.set(true);
    notify(SessionEnd::Asked);
    Some(0)
}

fn notify(event: SessionEnd) {
    NOTIFY.with(|notify| {
        if let Some(notify) = notify.borrow().as_ref() {
            notify(event);
        }
    });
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
/// ([`set_on_air`]); `notify` puts the End livestream question up and
/// withdraws it ([`SessionEnd`]). Call on the UI thread, once the main
/// window is open.
pub fn hold_session_end(window: &Window, notify: SessionEndNotify) -> OsResult<()> {
    hold_session_end_hwnd(hwnd(window)?, notify)
}

fn hold_session_end_hwnd(window: HWND, notify: SessionEndNotify) -> OsResult<()> {
    with_hook(window, |hook| hook.holds_session_end = true)?;
    NOTIFY.with(|slot| *slot.borrow_mut() = Some(notify));
    SESSION_WINDOW.set(Some(window as isize));
    REASON_SET.set(false);
    // A livestream already on air when the window opened.
    sync_reason()
}

/// A livestream went on air or left it: a sign-out waits or no longer does
/// at once, and the main window carries the block reason Windows shows, or
/// no longer does. A refused call is tried again at the next call and at
/// Windows' query. Call on the UI thread.
pub fn set_on_air(on_air: bool) -> OsResult<()> {
    ON_AIR.set(on_air);
    sync_reason()
}

/// The main window's block reason follows [`ON_AIR`]; [`REASON_SET`] moves
/// only once Windows took the change.
fn sync_reason() -> OsResult<()> {
    let Some(window) = SESSION_WINDOW.get() else {
        return Ok(());
    };
    let wanted = ON_AIR.get();
    if REASON_SET.get() == wanted {
        return Ok(());
    }
    set_block_reason(window as HWND, wanted)?;
    REASON_SET.set(wanted);
    Ok(())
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

/// The window's DPI scale (1.0 at 96 DPI).
fn scale_of(window: HWND) -> f64 {
    // SAFETY: a live window; 0 only for an invalid one.
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
}

/// The window's outer edges and its frame, side by side, in device pixels.
fn frame_of(window: HWND) -> OsResult<(Edges, FrameChrome)> {
    let mut outer = RECT::default();
    let mut client = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: a live window on this thread; the RECTs and POINT are ours.
    let measured = unsafe {
        GetWindowRect(window, &mut outer) != 0
            && GetClientRect(window, &mut client) != 0
            && ClientToScreen(window, &mut origin) != 0
    };
    if !measured {
        return Err(format!(
            "measuring the window's frame: {}",
            std::io::Error::last_os_error()
        ));
    }
    let chrome = FrameChrome {
        left: origin.x - outer.left,
        top: origin.y - outer.top,
        right: outer.right - (origin.x + client.right),
        bottom: outer.bottom - (origin.y + client.bottom),
    };
    Ok((
        Edges {
            left: outer.left,
            top: outer.top,
            right: outer.right,
            bottom: outer.bottom,
        },
        chrome,
    ))
}

/// The work area of the monitor the window is on (most of it), in device
/// pixels: the display less the taskbar.
fn work_area_of(window: HWND) -> OsResult<Edges> {
    // SAFETY: a live window; NEAREST always names a monitor.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is ours, its size set as the call requires.
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err("the window is on no monitor".into());
    }
    let work = info.rcWork;
    Ok(Edges {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    })
}

/// `Platform::content_room` (gap L3): the most content height, in points,
/// the window's monitor leaves: its work area less this window's frame.
pub fn content_room(window: &Window) -> OsResult<f64> {
    content_room_hwnd(hwnd(window)?)
}

fn content_room_hwnd(window: HWND) -> OsResult<f64> {
    let (_, chrome) = frame_of(window)?;
    let work = work_area_of(window)?;
    Ok(f64::from(work.bottom - work.top - chrome.height()) / scale_of(window))
}

/// `Platform::content_resize` (gap L3): the content takes `size` points,
/// the top-left corner kept, and the window moves back inside its monitor's
/// work area when it would run off it (`place_content_in_work_area`). Run
/// outside any GPUI update: Windows tells GPUI the new size at once.
pub fn content_resize(window: &Window, size: (f64, f64)) -> OsResult<Box<dyn FnOnce()>> {
    let window = hwnd(window)?;
    Ok(Box::new(move || {
        if let Err(error) = resize_content(window, size) {
            eprintln!("[videorc-app] the Preview window didn't resize: {error}");
        }
    }))
}

fn resize_content(window: HWND, size: (f64, f64)) -> OsResult<()> {
    let (outer, chrome) = frame_of(window)?;
    let work = work_area_of(window)?;
    let scale = scale_of(window);
    let content = (
        (size.0 * scale).round() as i32,
        (size.1 * scale).round() as i32,
    );
    let placed = place_content_in_work_area(outer, chrome, content, work);
    // SAFETY: a live window on this thread; no Z-order change, no activation.
    let moved = unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            placed.left,
            placed.top,
            placed.right - placed.left,
            placed.bottom - placed.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if moved == 0 {
        return Err(format!("SetWindowPos: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use windows_sys::Win32::System::Shutdown::ShutdownBlockReasonQuery;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ENDSESSION_LOGOFF, SWP_NOMOVE, SendMessageW, WMSZ_BOTTOM,
        WMSZ_RIGHT, WS_OVERLAPPEDWINDOW,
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

    /// Records what the hook tells the app.
    type Events = Rc<RefCell<Vec<SessionEnd>>>;

    fn recorder() -> (Events, SessionEndNotify) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        (events, Box::new(move |event| sink.borrow_mut().push(event)))
    }

    fn end_session(window: HWND, ending: bool) {
        // SAFETY: this test's window, on its own thread.
        unsafe {
            SendMessageW(
                window,
                WM_ENDSESSION,
                WPARAM::from(ending),
                ENDSESSION_LOGOFF as LPARAM,
            )
        };
    }

    /// Gap M8: on air, a sign-out waits, Windows has the reason to show and
    /// the question goes up; Cancel on Windows' screen withdraws it once;
    /// off air, the window says yes as before.
    #[test]
    fn a_sign_out_waits_while_on_air_with_the_reason_and_the_question() {
        let window = TestWindow::new();
        let (events, notify) = recorder();
        hold_session_end_hwnd(window.0, notify).expect("the main window holds the session end");

        // Off air: Windows' answer (the system class says yes), and the
        // query still reaches the app (B8: restarts wait for the answer).
        assert_ne!(query(window.0), 0);
        assert_eq!(*events.borrow(), [SessionEnd::Query]);
        assert_eq!(block_reason(window.0), None);
        // A cancelled session end that never asked withdraws nothing, but
        // its answer is passed on once.
        end_session(window.0, false);
        end_session(window.0, false);
        assert_eq!(
            *events.borrow(),
            [SessionEnd::Query, SessionEnd::End { ending: false }]
        );
        events.borrow_mut().clear();

        set_on_air(true).expect("the reason is set");
        assert_eq!(query(window.0), 0, "a sign-out waits");
        assert_eq!(
            *events.borrow(),
            [SessionEnd::Query, SessionEnd::Asked],
            "the question goes up"
        );
        assert_eq!(
            block_reason(window.0).as_deref(),
            Some(SESSION_END_BLOCK_REASON)
        );
        // Cancel on Windows' screen: the question the sign-out raised goes.
        end_session(window.0, false);
        end_session(window.0, false);
        assert_eq!(
            *events.borrow(),
            [
                SessionEnd::Query,
                SessionEnd::Asked,
                SessionEnd::End { ending: false },
                SessionEnd::Cancelled
            ],
            "withdrawn once"
        );
        events.borrow_mut().clear();

        set_on_air(false).expect("the reason is cleared");
        assert_ne!(query(window.0), 0, "off air again: a sign-out goes");
        assert_eq!(*events.borrow(), [SessionEnd::Query]);
        assert_eq!(block_reason(window.0), None);
        // The session ends: its answer is passed on once, and nothing is
        // withdrawn.
        end_session(window.0, true);
        end_session(window.0, true);
        assert_eq!(
            *events.borrow(),
            [SessionEnd::Query, SessionEnd::End { ending: true }]
        );
    }

    /// Review I2: a reason Windows refused is tried again, and the sign-out
    /// waits meanwhile. On air before the main window opened, the window
    /// takes the reason when it holds the session end; a reason lost since
    /// (standing in for a refused `ShutdownBlockReasonCreate`) comes back at
    /// Windows' query.
    #[test]
    fn a_refused_reason_is_tried_again() {
        set_on_air(true).expect("no window yet: nothing to set");
        let window = TestWindow::new();
        let (events, notify) = recorder();
        hold_session_end_hwnd(window.0, notify).expect("the reason is set on hold");
        assert_eq!(
            block_reason(window.0).as_deref(),
            Some(SESSION_END_BLOCK_REASON)
        );
        // The reason is gone while the app still means to be live.
        // SAFETY: this test's window, on its own thread.
        unsafe { ShutdownBlockReasonDestroy(window.0) };
        REASON_SET.set(false);
        assert_eq!(block_reason(window.0), None);
        // A repeated on-air call retries rather than taking an early return.
        set_on_air(true).expect("the reason is set again");
        assert_eq!(
            block_reason(window.0).as_deref(),
            Some(SESSION_END_BLOCK_REASON)
        );
        // SAFETY: as above.
        unsafe { ShutdownBlockReasonDestroy(window.0) };
        REASON_SET.set(false);
        // Windows' query sets it too, and the sign-out waits regardless.
        assert_eq!(query(window.0), 0);
        assert_eq!(
            block_reason(window.0).as_deref(),
            Some(SESSION_END_BLOCK_REASON)
        );
        assert_eq!(*events.borrow(), [SessionEnd::Query, SessionEnd::Asked]);
        set_on_air(false).expect("cleared");
    }

    /// Gap L3, review I1: a resize that would run off the bottom of the
    /// monitor's work area moves the window up; the whole window, title bar
    /// to bottom edge, stays inside the work area.
    #[test]
    fn a_resize_keeps_the_window_inside_the_work_area() {
        let window = TestWindow::new();
        let work = work_area_of(window.0).expect("a monitor");
        let (_, chrome) = frame_of(window.0).expect("a frame");
        let scale = scale_of(window.0);
        // Low on the screen, then content as tall as the room allows.
        // SAFETY: this test's window.
        unsafe {
            SetWindowPos(
                window.0,
                std::ptr::null_mut(),
                work.left + 50,
                work.bottom - 200,
                400,
                300,
                SWP_NOZORDER,
            )
        };
        let room = content_room_hwnd(window.0).expect("the room");
        assert_eq!(
            room,
            f64::from(work.bottom - work.top - chrome.height()) / scale
        );
        resize_content(window.0, (room * 9.0 / 16.0, room)).expect("resized");
        let (outer, _) = frame_of(window.0).expect("a frame");
        assert!(outer.top >= work.top, "{outer:?} in {work:?}");
        assert!(outer.bottom <= work.bottom, "{outer:?} in {work:?}");
        assert_eq!(outer.left, work.left + 50, "only moved up");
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

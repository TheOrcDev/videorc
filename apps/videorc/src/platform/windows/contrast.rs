//! A Windows contrast theme, followed live (#2990, parity W04).
//!
//! gpui-pre-windows hands the app `WM_SETTINGCHANGE` only for
//! `ImmersiveColorSet` (dark and light) and keeps `SPI_SETHIGHCONTRAST` for
//! itself, so the app listens on a top-level window of its own: hidden, never
//! shown, on a thread of its own with its own message loop. It is a top-level
//! window and not a message-only one (`HWND_MESSAGE`), because broadcasts
//! such as `WM_SETTINGCHANGE` reach only top-level windows. On each setting
//! or colour change it reads `SPI_GETHIGHCONTRAST` again
//! ([`super::high_contrast_on`]) and sends the value when it changed
//! (`videorc_app_core::desktop::windows_contrast`). `app::contrast` applies
//! it on the main thread, under any forced look.

use std::cell::RefCell;

use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::desktop::windows_contrast::{ContrastFollower, rereads_contrast};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostQuitMessage, RegisterClassExW, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::wide;

/// The listener window's class.
const CLASS_NAME: &str = "VideorcContrastListener";

thread_local! {
    /// The listener thread's sender and the last value it sent.
    static LISTENER: RefCell<Option<(UnboundedSender<bool>, ContrastFollower)>> =
        const { RefCell::new(None) };
}

/// Starts sending the contrast theme's state on `sender`: its value now,
/// then each change. False when the listener could not start (the value at
/// start still comes from `platform::increase_contrast_now`).
pub fn watch(sender: UnboundedSender<bool>) -> bool {
    let (started, ready) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("videorc-contrast".into())
        .spawn(move || listen(sender, started));
    if let Err(error) = spawned {
        eprintln!("[videorc-app] contrast: no listener thread ({error}); read at start only");
        return false;
    }
    ready.recv().unwrap_or(false)
}

/// The listener thread: the window, the first value, then the message loop
/// until the app no longer listens.
fn listen(sender: UnboundedSender<bool>, started: std::sync::mpsc::Sender<bool>) {
    let Some(window) = create_window() else {
        let _ = started.send(false);
        return;
    };
    let mut follower = ContrastFollower::default();
    if let Some(on) = follower.observe(super::high_contrast_on()) {
        let _ = sender.send(on);
    }
    LISTENER.with(|listener| *listener.borrow_mut() = Some((sender, follower)));
    let _ = started.send(true);

    let mut message = MSG::default();
    // SAFETY: `message` is ours; the loop reads this thread's queue, and the
    // window procedure runs on this thread.
    while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        // SAFETY: a message `GetMessageW` just filled in.
        unsafe { DispatchMessageW(&message) };
    }
    // SAFETY: the window this thread created; it is gone once the loop ends.
    unsafe { DestroyWindow(window) };
}

/// The hidden top-level window that receives setting broadcasts.
fn create_window() -> Option<HWND> {
    let class_name = wide(CLASS_NAME);
    // SAFETY: a null name asks for this executable's own module.
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_procedure),
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    // SAFETY: `class` is filled in and its name is NUL-terminated UTF-16 that
    // outlives the call (the system copies it).
    if unsafe { RegisterClassExW(&class) } == 0 {
        eprintln!("[videorc-app] contrast: the listener's window class was refused");
        return None;
    }
    // SAFETY: the class registered above; no parent, menu or creation data.
    // Never shown: no `WS_VISIBLE`, and a tool window stays off the taskbar.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            class_name.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if window.is_null() {
        eprintln!("[videorc-app] contrast: the listener's window was refused");
        return None;
    }
    Some(window)
}

/// The listener window's procedure: a setting or colour change reads the
/// contrast again and sends it when it changed. A send to an app that no
/// longer listens ends the loop. Every message then goes to
/// `DefWindowProcW`.
unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if rereads_contrast(message) {
        LISTENER.with(|listener| {
            if let Some((sender, follower)) = listener.borrow_mut().as_mut()
                && let Some(on) = follower.observe(super::high_contrast_on())
                && sender.send(on).is_err()
            {
                // SAFETY: called on this thread, which owns the loop.
                unsafe { PostQuitMessage(0) };
            }
        });
    }
    // SAFETY: the procedure's own arguments, passed on.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use videorc_app_core::desktop::windows_contrast;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_SETTINGCHANGE, WM_SYSCOLORCHANGE};

    /// app-core names the two messages by number (it has no Win32 binding);
    /// they are Windows' own.
    #[test]
    fn the_messages_are_windows_own() {
        assert_eq!(windows_contrast::WM_SETTINGCHANGE, WM_SETTINGCHANGE);
        assert_eq!(windows_contrast::WM_SYSCOLORCHANGE, WM_SYSCOLORCHANGE);
    }
}

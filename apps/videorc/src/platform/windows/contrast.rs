//! A Windows contrast theme, followed live (#2990, parity W04).
//!
//! gpui-pre-windows hands the app `WM_SETTINGCHANGE` only for
//! `ImmersiveColorSet` (dark and light) and keeps `SPI_SETHIGHCONTRAST` for
//! itself, so the app listens on a top-level window of its own: hidden, never
//! shown, on a thread of its own with its own message loop. It is a top-level
//! window and not a message-only one (`HWND_MESSAGE`), because broadcasts
//! such as `WM_SETTINGCHANGE` reach only top-level windows. On each setting
//! or colour change it reads `SPI_GETHIGHCONTRAST` again
//! ([`super::high_contrast_on`]) with the theme's system colours
//! ([`super::contrast_colors`]), and sends the contrast when either changed
//! (`videorc_app_core::desktop::windows_contrast`), so a switch from one
//! contrast theme to another is sent too. `app::contrast` applies it on the
//! main thread, under any forced look, with the colours the listener saw
//! ([`observed_colors`]), never a later read of its own: a palette that
//! changed and changed back before the listener saw it would otherwise stay
//! in the app.

use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};

use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::desktop::windows_contrast::{
    ContrastFollower, class_is_usable, rereads_contrast,
};
use windows_sys::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostQuitMessage, RegisterClassExW, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::wide;

/// What the listener follows: the contrast and, while it is on, its colours.
type Reading = (bool, Option<videorc_kit::theme::SystemColors>);

/// The contrast and its colours now.
fn read() -> Reading {
    (super::high_contrast_on(), super::contrast_colors())
}

/// The listener window's class.
const CLASS_NAME: &str = "VideorcContrastListener";

/// The colours in the reading the listener last passed on, set before each
/// send: the app's last update always comes after the last change here.
static OBSERVED: Observed = Mutex::new(None);

/// A reading's colours, once one was passed on.
type Observed = Mutex<Option<Option<videorc_kit::theme::SystemColors>>>;

/// The contrast theme's colours as the listener last saw them, or `None`
/// before it has seen any (then read them now).
pub fn observed_colors() -> Option<Option<videorc_kit::theme::SystemColors>> {
    observed_in(&OBSERVED)
}

fn observed_in(slot: &Observed) -> Option<Option<videorc_kit::theme::SystemColors>> {
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records a reading to pass on in `slot`, then hands back its contrast to
/// send.
fn record_in(slot: &Observed, (on, colors): Reading) -> bool {
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(colors);
    on
}

fn record(reading: Reading) -> bool {
    record_in(&OBSERVED, reading)
}

thread_local! {
    /// The listener thread's sender and the last value it sent.
    static LISTENER: RefCell<Option<(UnboundedSender<bool>, ContrastFollower<Reading>)>> =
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
    if let Some(reading) = follower.observe(read()) {
        let _ = sender.send(record(reading));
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

/// Whether the listener's window class is registered: once per process. A
/// class lives until the process ends and the listener never unregisters it,
/// so a second `watch` (a restarted listener, the tests) reuses it; were it
/// registered again, Windows would refuse with `ERROR_CLASS_ALREADY_EXISTS`,
/// which [`class_is_usable`] accepts too.
static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

fn register_class(instance: HINSTANCE, class_name: &[u16]) -> bool {
    *CLASS_REGISTERED.get_or_init(|| {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        // SAFETY: `class` is filled in and its name is NUL-terminated UTF-16
        // that outlives the call (the system copies it).
        let atom = unsafe { RegisterClassExW(&class) };
        let last_error = if atom == 0 {
            // SAFETY: reads this thread's last error, right after the call.
            unsafe { GetLastError() }
        } else {
            0
        };
        let usable = class_is_usable(atom, last_error);
        if !usable {
            eprintln!(
                "[videorc-app] contrast: the listener's window class was refused ({last_error})"
            );
        }
        usable
    })
}

/// The hidden top-level window that receives setting broadcasts.
fn create_window() -> Option<HWND> {
    let class_name = wide(CLASS_NAME);
    // SAFETY: a null name asks for this executable's own module.
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if !register_class(instance, &class_name) {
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
/// contrast again and sends it when it changed. Once the app no longer
/// listens (its receiver is gone, or a send fails), the next such message
/// ends the loop, whether or not the contrast changed. Every message then
/// goes to `DefWindowProcW`.
unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if rereads_contrast(message) {
        LISTENER.with(|listener| {
            let mut listener = listener.borrow_mut();
            let Some((sender, follower)) = listener.as_mut() else {
                return;
            };
            let gone = sender.is_closed()
                || follower
                    .observe(read())
                    .is_some_and(|reading| sender.send(record(reading)).is_err());
            if gone {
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

    /// What the app applies is the reading the listener sent last, not a
    /// read of its own: a palette sent and then changed back is sent again.
    #[test]
    fn the_app_takes_the_colours_the_listener_sent() {
        use videorc_app_core::desktop::windows_contrast::ContrastFollower;
        use videorc_kit::theme::SystemColors;
        let a = SystemColors {
            window: 0x000000ff,
            window_text: 0xffffffff,
            highlight: 0xd6b4fdff,
            highlight_text: 0x2b2b2bff,
            hotlight: 0x75e9fcff,
            gray_text: 0xa6a6a6ff,
            button_face: 0x000000ff,
            button_text: 0xffffffff,
        };
        let b = SystemColors {
            window: 0xfffaefff,
            ..a
        };
        // A slot of its own: another test here starts the real listener.
        let slot = std::sync::Mutex::new(None);
        assert_eq!(super::observed_in(&slot), None);
        let mut follower = ContrastFollower::default();
        let mut sent = Vec::new();
        for reading in [(true, Some(a)), (true, Some(b)), (true, Some(a))] {
            if let Some(reading) = follower.observe(reading) {
                sent.push(super::record_in(&slot, reading));
            }
        }
        assert_eq!(sent, [true, true, true]);
        assert_eq!(super::observed_in(&slot), Some(Some(a)));
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_SETTINGCHANGE, WM_SYSCOLORCHANGE};

    /// app-core names the system colours by index; they are Windows' own.
    #[test]
    fn the_colour_indexes_are_windows_own() {
        use windows_sys::Win32::Graphics::Gdi::{
            COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
            COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        };
        let windows = [
            COLOR_WINDOW,
            COLOR_WINDOWTEXT,
            COLOR_HIGHLIGHT,
            COLOR_HIGHLIGHTTEXT,
            COLOR_HOTLIGHT,
            COLOR_GRAYTEXT,
            COLOR_BTNFACE,
            COLOR_BTNTEXT,
        ];
        assert_eq!(windows_contrast::SYSTEM_COLOR_INDEXES, windows);
    }

    /// app-core names the two messages by number (it has no Win32 binding);
    /// they are Windows' own.
    #[test]
    fn the_messages_are_windows_own() {
        assert_eq!(windows_contrast::WM_SETTINGCHANGE, WM_SETTINGCHANGE);
        assert_eq!(windows_contrast::WM_SYSCOLORCHANGE, WM_SYSCOLORCHANGE);
        assert_eq!(
            windows_contrast::ERROR_CLASS_ALREADY_EXISTS,
            windows_sys::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
        );
    }

    /// Windows' own answer to a second registration of one class in one
    /// process is `ERROR_CLASS_ALREADY_EXISTS`, and `class_is_usable` takes it
    /// (a class of this test's own, so the listener's `OnceLock` is not used).
    #[test]
    fn a_second_registration_is_refused_as_already_existing_and_still_usable() {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{RegisterClassExW, WNDCLASSEXW};

        let name = super::wide("VideorcContrastListenerTwiceTest");
        // SAFETY: a null name asks for this executable's own module.
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(super::window_procedure),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        // SAFETY: `class` is filled in; its name outlives both calls.
        let first = unsafe { RegisterClassExW(&class) };
        assert_ne!(first, 0, "the first registration");
        // SAFETY: as above.
        let second = unsafe { RegisterClassExW(&class) };
        // SAFETY: this thread's last error, right after the call.
        let error = unsafe { GetLastError() };
        assert_eq!(
            (second, error),
            (0, windows_contrast::ERROR_CLASS_ALREADY_EXISTS)
        );
        assert!(windows_contrast::class_is_usable(second, error));
    }

    /// Two listeners in one process both start (Neon's review of #3004: the
    /// second used to fail on its class and lose live contrast), and each
    /// sends the contrast's value at start.
    #[test]
    fn a_second_watch_in_one_process_starts_too() {
        let (first, mut first_values) = tokio::sync::mpsc::unbounded_channel();
        let (second, mut second_values) = tokio::sync::mpsc::unbounded_channel();
        assert!(super::watch(first), "the first listener");
        assert!(super::watch(second), "the second listener");
        let now = super::super::high_contrast_on();
        assert_eq!(first_values.try_recv(), Ok(now));
        assert_eq!(second_values.try_recv(), Ok(now));
    }
}

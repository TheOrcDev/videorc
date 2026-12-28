//! Where the pointer is over the scene's captured screen or window, for Focus
//! zoom (plan 269 S1) and Point (plan 274). Read once per render tick, and
//! only while a zoom shows or eases (`FocusZoomControl::tick`) or Point keeps
//! its short history.
//!
//! - macOS: `CGEventGetLocation` of a fresh event (global points, top-left
//!   origin, no permission needed) against the display's `CGDisplayBounds`,
//!   or the window's `kCGWindowBounds`, which is looked up at most
//!   [`WINDOW_BOUNDS_REFRESH`] apart: a window moves rarely and the list
//!   lookup costs more than a tick should. Where that window sits in the
//!   captured frame is what ScreenCaptureKit reported with the frame
//!   ([`ContentPlace`]): a resized window keeps the top left corner and
//!   leaves the right or the bottom of the frame empty, until the capture has
//!   taken its new size (`window_size_follow.rs`).
//! - Windows (plan 269 S6): `GetCursorPos` against the DXGI output's monitor
//!   rectangle (`GetMonitorInfoW`), or the whole virtual screen for the GDI
//!   desktop, both read in physical pixels: the backend is not DPI aware, so
//!   each read switches its own thread to per-monitor awareness and back.
//!   The monitor is looked up at most [`WINDOW_BOUNDS_REFRESH`] apart.
//!   Windows captures no single window natively, so there is none to place.
//! - Linux X11 (plan 269 S6): `XQueryPointer` on the root window against the
//!   monitor the desktop portal shared (the stream's position and size, in
//!   root coordinates on X11). A shared window gives no position, so it has
//!   no pointer. Wayland shares no global pointer: unavailable, with its own
//!   reason ([`PointerPlatform::Wayland`]).

use crate::focus_zoom::SourcePoint;
use crate::frame_store::ContentPlace;
use crate::protocol::SourceSelection;

/// Whether this computer can read the pointer for Focus zoom and Point.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // Wayland and no X are Linux's
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPlatform {
    Readable,
    /// A Linux Wayland session: no app may read the global pointer.
    Wayland,
    /// No way to read it here (a Linux box with no X display, another OS).
    Unsupported,
    /// Linux X11 with a window shared through the portal, which says
    /// nothing of where the window is, so the pointer can't be placed on it.
    SharedWindow,
}

/// This computer's [`PointerPlatform`], decided once per process: the
/// session type does not change under a running app.
pub fn availability() -> PointerPlatform {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        PointerPlatform::Readable
    }
    #[cfg(target_os = "linux")]
    {
        linux::availability()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        PointerPlatform::Unsupported
    }
}

/// Whether this computer can read the pointer.
#[cfg(test)]
pub fn platform_supported() -> bool {
    availability() == PointerPlatform::Readable
}

/// Whether the pointer can be placed on what `selection` captures: as
/// [`availability`], except a window the Linux portal shared, which has no
/// place (Neon review, #3286: Focus zoom would zoom on its middle).
pub fn availability_for(selection: Option<&SourceSelection>) -> PointerPlatform {
    placed(availability(), cfg!(target_os = "linux"), selection)
}

fn placed(
    platform: PointerPlatform,
    linux: bool,
    selection: Option<&SourceSelection>,
) -> PointerPlatform {
    if platform == PointerPlatform::Readable
        && linux
        && selection.is_some_and(|selection| selection.window_id.is_some())
    {
        PointerPlatform::SharedWindow
    } else {
        platform
    }
}

/// Which kind of Linux session the environment names. Wayland wins: under
/// Xwayland `DISPLAY` is set too, but the X server sees the pointer only
/// over X windows, so it would read wrong, not absent.
#[cfg(any(test, target_os = "linux"))]
fn linux_session(env: &dyn Fn(&str) -> Option<String>) -> PointerPlatform {
    let set = |key: &str| env(key).is_some_and(|value| !value.is_empty());
    if set("WAYLAND_DISPLAY")
        || env("XDG_SESSION_TYPE").is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
    {
        PointerPlatform::Wayland
    } else if set("DISPLAY") {
        PointerPlatform::Readable
    } else {
        PointerPlatform::Unsupported
    }
}

/// The monitor a portal stream shows, in root-window coordinates. The
/// stream's `position` places it; without one (an older portal) the stream
/// is placed at the origin only when it is the whole root, as one monitor
/// is, since any other place would be a guess.
#[cfg(any(test, target_os = "linux"))]
fn portal_monitor_rect(
    position: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    root: Option<(u32, u32)>,
) -> Option<PointerRect> {
    let (width, height) = size.filter(|(width, height)| *width > 0 && *height > 0)?;
    let (x, y) = match position {
        Some(position) => position,
        None if root == Some((width, height)) => (0, 0),
        None => return None,
    };
    Some(PointerRect {
        x: f64::from(x),
        y: f64::from(y),
        width: f64::from(width),
        height: f64::from(height),
    })
}

/// How long a window's (or a Windows monitor's) looked-up bounds are trusted.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub const WINDOW_BOUNDS_REFRESH: std::time::Duration = std::time::Duration::from_millis(250);

/// A rectangle in the same space as the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The pointer as a point of the captured picture, or `None` when it is off
/// it (the zoom then holds where it was) or the rectangle is empty.
pub fn normalize_pointer(x: f64, y: f64, rect: PointerRect) -> Option<SourcePoint> {
    if !(rect.width > 0.0 && rect.height > 0.0) || !x.is_finite() || !y.is_finite() {
        return None;
    }
    let point = SourcePoint {
        x: (x - rect.x) / rect.width,
        y: (y - rect.y) / rect.height,
    };
    ((0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y)).then_some(point)
}

/// A point of the captured screen or window as a point of its frame, by where
/// the capture said the picture sits in it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only macOS reports a place
pub fn point_in_frame(point: SourcePoint, content: ContentPlace) -> SourcePoint {
    SourcePoint {
        x: content.x + point.x * content.width,
        y: content.y + point.y * content.height,
    }
}

/// Where the picture sits in its frame. A display's frame is made in the
/// display's own shape, so it fills it, and its report (nobody has measured
/// one yet) isn't asked. A window may have been resized since its capture
/// started, so it is where the capture `reported` it, and without a report
/// its place is unknown.
pub fn content_place(is_window: bool, reported: Option<ContentPlace>) -> Option<ContentPlace> {
    if is_window {
        reported
    } else {
        Some(ContentPlace::WHOLE)
    }
}

/// This tick's pointer over the selection's screen or window, as a point of
/// the captured frame (`content`: where the capture said the picture sits in
/// the last frame).
pub fn read_pointer(
    selection: &SourceSelection,
    content: Option<ContentPlace>,
) -> Option<SourcePoint> {
    #[cfg(target_os = "macos")]
    {
        macos::read_pointer(selection, content)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = content;
        windows_pointer::read_pointer(selection)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = content;
        linux::read_pointer(selection)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (selection, content);
        None
    }
}

/// Where a captured display or window is on the desktop (plan 283): global
/// points on macOS, physical pixels on Windows. `None` when it can't be told,
/// or a window isn't on screen now. Linux says nothing yet.
pub fn source_place(
    kind: &crate::protocol::SceneSourceKind,
    device_id: &str,
) -> Option<PointerRect> {
    #[cfg(target_os = "macos")]
    {
        macos::source_place(kind, device_id)
    }
    #[cfg(target_os = "windows")]
    {
        windows_pointer::source_place(kind, device_id)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (kind, device_id);
        None
    }
}

/// The portal granted a monitor stream (Linux): where it sits, for the
/// pointer, for as long as the returned share lives. Dropping it (the
/// capture ending, or unwinding from a panic) forgets the monitor, and an
/// older capture ending late never forgets a newer one's.
#[cfg(target_os = "linux")]
pub fn portal_monitor_shared(
    position: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
) -> PortalMonitorShare {
    PortalMonitorShare(linux::monitor_shared(position, size))
}

/// A shared monitor's place, held by its capture (see
/// [`portal_monitor_shared`]).
#[cfg(target_os = "linux")]
#[must_use = "the monitor is forgotten when the share drops"]
pub struct PortalMonitorShare(u64);

#[cfg(target_os = "linux")]
impl Drop for PortalMonitorShare {
    fn drop(&mut self) {
        linux::monitor_ended(self.0);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::time::Instant;

    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_core_graphics::CGDisplayBounds;
    use objc2_foundation::NSString;

    use super::{
        PointerRect, WINDOW_BOUNDS_REFRESH, content_place, normalize_pointer, point_in_frame,
    };
    use crate::focus_zoom::SourcePoint;
    use crate::frame_store::ContentPlace;
    use crate::protocol::SourceSelection;
    use crate::screen_capture::{
        parse_screencapturekit_display_id, parse_screencapturekit_window_id,
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *mut c_void) -> CgPoint;
        fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> *mut AnyObject;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }

    #[derive(Clone, Copy)]
    struct WindowPlace {
        rect: PointerRect,
        on_screen: bool,
    }

    /// `kCGWindowListOptionIncludingWindow`: just the window named.
    const INCLUDING_WINDOW: u32 = 1 << 3;

    thread_local! {
        static WINDOW_BOUNDS: RefCell<Option<(u32, Instant, Option<WindowPlace>)>> =
            const { RefCell::new(None) };
    }

    fn pointer_location() -> Option<(f64, f64)> {
        // SAFETY: a NULL source is documented; the event is released here
        // under the CF create rule.
        unsafe {
            let event = CGEventCreate(std::ptr::null());
            if event.is_null() {
                return None;
            }
            let location = CGEventGetLocation(event);
            CFRelease(event as *const c_void);
            Some((location.x, location.y))
        }
    }

    fn display_rect(display_id: u32) -> PointerRect {
        let bounds = CGDisplayBounds(display_id);
        PointerRect {
            x: bounds.origin.x,
            y: bounds.origin.y,
            width: bounds.size.width,
            height: bounds.size.height,
        }
    }

    unsafe fn number(dict: &AnyObject, key: &str) -> Option<f64> {
        unsafe {
            let value: Option<Retained<AnyObject>> =
                msg_send![dict, objectForKey: &*NSString::from_str(key)];
            value.map(|value| msg_send![&*value, doubleValue])
        }
    }

    fn lookup_window(window_id: u32) -> Option<WindowPlace> {
        crate::autorelease_pool::with_autorelease_pool(|| {
            // SAFETY: CG hands over the array under the copy rule; every
            // object read from it is a dictionary of the documented keys.
            unsafe {
                let windows =
                    Retained::from_raw(CGWindowListCopyWindowInfo(INCLUDING_WINDOW, window_id))?;
                let count: usize = msg_send![&*windows, count];
                if count == 0 {
                    return None;
                }
                let window: Retained<AnyObject> = msg_send![&*windows, objectAtIndex: 0usize];
                // The key is there only while the window is on screen (not
                // minimized, hidden or on another Space).
                let on_screen = number(&window, "kCGWindowIsOnscreen") == Some(1.0);
                let bounds: Option<Retained<AnyObject>> = msg_send![
                    &*window,
                    objectForKey: &*NSString::from_str("kCGWindowBounds")
                ];
                let bounds = bounds?;
                Some(WindowPlace {
                    rect: PointerRect {
                        x: number(&bounds, "X")?,
                        y: number(&bounds, "Y")?,
                        width: number(&bounds, "Width")?,
                        height: number(&bounds, "Height")?,
                    },
                    on_screen,
                })
            }
        })
    }

    fn window_place(window_id: u32) -> Option<WindowPlace> {
        let now = Instant::now();
        WINDOW_BOUNDS.with_borrow_mut(|cache| {
            if let Some((id, at, place)) = *cache
                && id == window_id
                && now.saturating_duration_since(at) < WINDOW_BOUNDS_REFRESH
            {
                return place;
            }
            let place = lookup_window(window_id);
            *cache = Some((window_id, now, place));
            place
        })
    }

    pub(super) fn source_place(
        kind: &crate::protocol::SceneSourceKind,
        device_id: &str,
    ) -> Option<PointerRect> {
        use crate::protocol::SceneSourceKind;
        match kind {
            SceneSourceKind::Window => window_place(parse_screencapturekit_window_id(device_id)?)
                .filter(|place| place.on_screen)
                .map(|place| place.rect),
            SceneSourceKind::Screen => {
                Some(display_rect(parse_screencapturekit_display_id(device_id)?))
            }
            SceneSourceKind::Camera | SceneSourceKind::TestPattern => None,
        }
    }

    pub(super) fn read_pointer(
        selection: &SourceSelection,
        content: Option<ContentPlace>,
    ) -> Option<SourcePoint> {
        let window_id = selection
            .window_id
            .as_deref()
            .and_then(parse_screencapturekit_window_id);
        let content = content_place(window_id.is_some(), content)?;
        let rect = match window_id {
            Some(window_id) => window_place(window_id)?.rect,
            None => display_rect(
                selection
                    .screen_id
                    .as_deref()
                    .and_then(parse_screencapturekit_display_id)?,
            ),
        };
        let (x, y) = pointer_location()?;
        Some(point_in_frame(normalize_pointer(x, y, rect)?, content))
    }
}

#[cfg(target_os = "windows")]
mod windows_pointer {
    use std::cell::RefCell;
    use std::time::Instant;

    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        SetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    use super::{PointerRect, WINDOW_BOUNDS_REFRESH, normalize_pointer};
    use crate::focus_zoom::SourcePoint;
    use crate::protocol::SourceSelection;
    use crate::screen_capture::is_windows_gdigrab_desktop_screen_id;
    use crate::windows_displays::WindowsScreenId;

    /// A screen's monitor handle, found through DXGI at most
    /// [`MONITOR_REFIND`] apart (a display change can hand a handle to
    /// another monitor), and its rectangle, read again at most
    /// [`WINDOW_BOUNDS_REFRESH`] apart (Neon review, #3286).
    struct Monitor {
        screen_id: String,
        handle: Option<HMONITOR>,
        /// The display change count the handle was found at: after a change
        /// it can be another monitor's.
        generation: u64,
        found_at: Instant,
        read_at: Instant,
        rect: Option<PointerRect>,
    }

    const MONITOR_REFIND: std::time::Duration = std::time::Duration::from_secs(5);

    thread_local! {
        static MONITOR: RefCell<Option<Monitor>> = const { RefCell::new(None) };
    }

    /// The calling thread reads physical pixels while this lives: the
    /// backend is DPI unaware, and its virtualized coordinates would put the
    /// pointer in the wrong place on a scaled monitor.
    struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

    impl PhysicalPixels {
        fn enter() -> Self {
            // SAFETY: a documented pseudo-handle; the old context comes back
            // (NULL on failure, when there is nothing to restore).
            Self(unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            })
        }
    }

    impl Drop for PhysicalPixels {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                // SAFETY: the context this thread had before `enter`.
                unsafe { SetThreadDpiAwarenessContext(self.0) };
            }
        }
    }

    fn rect(rect: RECT) -> PointerRect {
        PointerRect {
            x: f64::from(rect.left),
            y: f64::from(rect.top),
            width: f64::from(rect.right - rect.left),
            height: f64::from(rect.bottom - rect.top),
        }
    }

    fn desktop_rect() -> PointerRect {
        // SAFETY: plain metrics reads.
        let (x, y, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        PointerRect {
            x: f64::from(x),
            y: f64::from(y),
            width: f64::from(width),
            height: f64::from(height),
        }
    }

    fn find_monitor(screen_id: &str) -> Option<HMONITOR> {
        let source = WindowsScreenId::parse(screen_id)?;
        crate::windows_graphics_capture::monitor_for_source(source).ok()
    }

    fn monitor_rect(monitor: HMONITOR) -> Option<PointerRect> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is sized as the call requires; a stale handle
        // fails the call rather than reading another monitor.
        unsafe { GetMonitorInfoW(monitor, &mut info) }
            .as_bool()
            .then(|| rect(info.rcMonitor))
    }

    /// The screen's rectangle in physical pixels: the GDI desktop is the
    /// virtual screen; a DXGI output is its monitor, whose handle is found
    /// once and kept while it reads (a stale one is looked up again).
    fn screen_rect(screen_id: &str) -> Option<PointerRect> {
        if is_windows_gdigrab_desktop_screen_id(screen_id) {
            return Some(desktop_rect());
        }
        let now = Instant::now();
        let generation = crate::device_watch::topology_generation();
        MONITOR.with_borrow_mut(|cache| {
            let fresh = cache.as_ref().is_some_and(|monitor| {
                monitor.screen_id == screen_id
                    && monitor.generation == generation
                    && now.saturating_duration_since(monitor.read_at) < WINDOW_BOUNDS_REFRESH
            });
            if fresh {
                return cache.as_ref().and_then(|monitor| monitor.rect);
            }
            let known = cache
                .as_ref()
                .filter(|monitor| {
                    monitor.screen_id == screen_id
                        && monitor.generation == generation
                        && now.saturating_duration_since(monitor.found_at) < MONITOR_REFIND
                })
                .and_then(|monitor| Some((monitor.handle?, monitor.found_at)));
            let (handle, found_at, rect) = match known
                .and_then(|(handle, found_at)| Some((handle, found_at, monitor_rect(handle)?)))
            {
                Some((handle, found_at, rect)) => (Some(handle), found_at, Some(rect)),
                None => {
                    let handle = find_monitor(screen_id);
                    (handle, now, handle.and_then(monitor_rect))
                }
            };
            *cache = Some(Monitor {
                screen_id: screen_id.to_string(),
                handle,
                generation,
                found_at,
                read_at: now,
                rect,
            });
            rect
        })
    }

    /// A display's place. Windows captures no single window natively.
    pub(super) fn source_place(
        kind: &crate::protocol::SceneSourceKind,
        device_id: &str,
    ) -> Option<PointerRect> {
        if *kind != crate::protocol::SceneSourceKind::Screen {
            return None;
        }
        let _physical = PhysicalPixels::enter();
        screen_rect(device_id)
    }

    pub(super) fn read_pointer(selection: &SourceSelection) -> Option<SourcePoint> {
        // Windows captures no single window natively: nothing to place.
        if selection.window_id.is_some() {
            return None;
        }
        let screen_id = selection.screen_id.as_deref()?;
        let _physical = PhysicalPixels::enter();
        let rect = screen_rect(screen_id)?;
        let mut point = POINT::default();
        // SAFETY: `point` is a valid out pointer.
        unsafe { GetCursorPos(&mut point) }.ok()?;
        normalize_pointer(f64::from(point.x), f64::from(point.y), rect)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, Window};
    use x11rb::rust_connection::RustConnection;

    use super::{PointerPlatform, linux_session, normalize_pointer, portal_monitor_rect};
    use crate::focus_zoom::SourcePoint;
    use crate::linux_portal_capture::{PortalSourceType, parse_portal_source_id};
    use crate::protocol::SourceSelection;

    /// A lost X connection is opened again at most this often.
    const RECONNECT_EVERY: Duration = Duration::from_secs(1);

    struct X {
        connection: RustConnection,
        root: Window,
    }

    #[derive(Default)]
    struct XState {
        x: Option<X>,
        last_attempt: Option<Instant>,
    }

    /// The shared monitor: its token, position and size.
    type Monitor = (u64, Option<(i32, i32)>, Option<(u32, u32)>);

    static X_STATE: Mutex<XState> = Mutex::new(XState {
        x: None,
        last_attempt: None,
    });
    static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);
    static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    fn connect() -> Option<X> {
        let (connection, screen) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        Some(X { connection, root })
    }

    pub(super) fn availability() -> PointerPlatform {
        static AVAILABILITY: OnceLock<PointerPlatform> = OnceLock::new();
        *AVAILABILITY.get_or_init(|| {
            let session = linux_session(&|key| std::env::var(key).ok());
            if session != PointerPlatform::Readable {
                return session;
            }
            // An X display named but not reachable reads nothing.
            let x = connect();
            let readable = x.is_some();
            let mut state = X_STATE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.x = x;
            state.last_attempt = Some(Instant::now());
            if readable {
                PointerPlatform::Readable
            } else {
                PointerPlatform::Unsupported
            }
        })
    }

    pub(super) fn monitor_shared(position: Option<(i32, i32)>, size: Option<(u32, u32)>) -> u64 {
        let token = NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *MONITOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((token, position, size));
        token
    }

    pub(super) fn monitor_ended(token: u64) {
        let mut monitor = MONITOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if monitor.is_some_and(|(shared, _, _)| shared == token) {
            *monitor = None;
        }
    }

    /// The pointer in root coordinates, and the root's size when asked.
    type Reading = ((i32, i32), Option<(u32, u32)>);

    /// The pointer and the root's size, in root coordinates, or `None` when
    /// the pointer is on another X screen or the connection is gone (it is
    /// opened again later).
    fn query(need_root_size: bool) -> Option<Reading> {
        let mut state = X_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.x.is_none() {
            let now = Instant::now();
            if state
                .last_attempt
                .is_some_and(|at| now.saturating_duration_since(at) < RECONNECT_EVERY)
            {
                return None;
            }
            state.last_attempt = Some(now);
            state.x = connect();
        }
        let x = state.x.as_ref()?;
        let answer = (|| {
            let pointer = x.connection.query_pointer(x.root).ok()?.reply().ok()?;
            let root_size = if need_root_size {
                let geometry = x.connection.get_geometry(x.root).ok()?.reply().ok()?;
                Some((u32::from(geometry.width), u32::from(geometry.height)))
            } else {
                None
            };
            Some((pointer, root_size))
        })();
        let Some((pointer, root_size)) = answer else {
            state.x = None;
            return None;
        };
        pointer.same_screen.then_some((
            (i32::from(pointer.root_x), i32::from(pointer.root_y)),
            root_size,
        ))
    }

    pub(super) fn read_pointer(selection: &SourceSelection) -> Option<SourcePoint> {
        if availability() != PointerPlatform::Readable {
            return None;
        }
        // A shared window: the portal says nothing of where it is.
        if selection.window_id.is_some() {
            return None;
        }
        let screen_id = selection.screen_id.as_deref()?;
        if parse_portal_source_id(screen_id) != Some(PortalSourceType::Monitor) {
            return None;
        }
        let (_, position, size) = (*MONITOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))?;
        let ((x, y), root) = query(position.is_none())?;
        let rect = portal_monitor_rect(position, size, root)?;
        normalize_pointer(f64::from(x), f64::from(y), rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: PointerRect = PointerRect {
        x: 100.0,
        y: 50.0,
        width: 200.0,
        height: 100.0,
    };

    #[test]
    fn the_pointer_is_a_point_of_the_picture() {
        assert_eq!(
            normalize_pointer(200.0, 100.0, RECT),
            Some(SourcePoint { x: 0.5, y: 0.5 })
        );
        assert_eq!(
            normalize_pointer(100.0, 150.0, RECT),
            Some(SourcePoint { x: 0.0, y: 1.0 })
        );
    }

    #[test]
    fn off_the_picture_is_no_point() {
        assert_eq!(normalize_pointer(99.0, 100.0, RECT), None);
        assert_eq!(normalize_pointer(200.0, 151.0, RECT), None);
        assert_eq!(normalize_pointer(f64::NAN, 100.0, RECT), None);
        assert_eq!(
            normalize_pointer(0.0, 0.0, PointerRect { width: 0.0, ..RECT }),
            None
        );
    }

    #[test]
    fn a_display_on_the_left_of_the_main_one_has_negative_points() {
        let left = PointerRect {
            x: -1440.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
        };
        assert_eq!(
            normalize_pointer(-720.0, 450.0, left),
            Some(SourcePoint { x: 0.5, y: 0.5 })
        );
    }

    /// What ScreenCaptureKit reported for one window whose capture started at
    /// 960 x 624 points, resized while it ran (macOS 26.5.1, a 2x display, a
    /// frame of 1662 x 1080): the window's size, `contentRect`'s size in
    /// points (its corner was 0, 0 every time), and the last column and row
    /// of the frame the window really covered.
    const MEASURED: [[(f64, f64); 3]; 4] = [
        [
            (960.0, 624.0),
            (830.7692527770996, 540.0000143051147),
            (1661.0, 1079.0),
        ],
        [
            (900.0, 400.0),
            (831.0000121593475, 369.3333387374878),
            (1661.0, 738.0),
        ],
        [
            (500.0, 600.0),
            (449.99998807907104, 539.9999856948853),
            (899.0, 1079.0),
        ],
        [
            (1100.0, 500.0),
            (830.9999942779541, 377.7272701263428),
            (1661.0, 755.0),
        ],
    ];
    const MEASURED_FRAME: (u32, u32) = (1662, 1080);

    fn measured(size: (f64, f64)) -> ContentPlace {
        ContentPlace::reported((0.0, 0.0, size.0, size.1), 2.0, MEASURED_FRAME)
            .expect("a real report")
    }

    #[test]
    fn a_resized_window_is_where_the_mac_put_it() {
        let (width, height) = (f64::from(MEASURED_FRAME.0), f64::from(MEASURED_FRAME.1));
        for [window, size, last] in MEASURED {
            let place = measured(size);
            let pixel = |x, y| {
                let point = point_in_frame(SourcePoint { x, y }, place);
                (point.x * width, point.y * height)
            };
            assert_eq!(
                pixel(0.0, 0.0),
                (0.0, 0.0),
                "{window:?}: the top left corner"
            );
            let end = pixel(1.0, 1.0);
            // The end is past the last covered pixel, by no more than that pixel.
            assert!(
                end.0 > last.0 && end.0 <= last.0 + 1.001,
                "{window:?}: {end:?} against column {}",
                last.0
            );
            assert!(
                end.1 > last.1 && end.1 <= last.1 + 1.001,
                "{window:?}: {end:?} against row {}",
                last.1
            );
            // And the middle of the window is the middle of what it covers.
            let middle = pixel(0.5, 0.5);
            assert!((middle.0 - end.0 / 2.0).abs() < 1e-9);
            assert!((middle.1 - end.1 / 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_picture_away_from_the_corner_is_followed_too() {
        // Nothing here knows about corners: the report is the place.
        let place = ContentPlace::reported((100.0, 50.0, 400.0, 300.0), 2.0, (1600, 800)).unwrap();
        assert_eq!(
            point_in_frame(SourcePoint { x: 0.5, y: 1.0 }, place),
            SourcePoint {
                x: 600.0 / 1600.0,
                y: 700.0 / 800.0
            }
        );
    }

    #[test]
    fn a_display_fills_its_frame_and_a_window_is_where_it_was_reported() {
        assert_eq!(content_place(false, None), Some(ContentPlace::WHOLE));
        assert_eq!(content_place(true, None), None);
        let place = measured(MEASURED[1][1]);
        assert_eq!(content_place(true, Some(place)), Some(place));
        assert_eq!(content_place(false, Some(place)), Some(ContentPlace::WHOLE));
        let point = SourcePoint { x: 0.25, y: 0.75 };
        assert_eq!(point_in_frame(point, ContentPlace::WHOLE), point);
    }

    #[test]
    fn a_wayland_session_never_reads_the_pointer() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_string())
            }
        };
        // Xwayland sets DISPLAY too; Wayland still wins.
        assert_eq!(
            linux_session(&env(&[("WAYLAND_DISPLAY", "wayland-1"), ("DISPLAY", ":0")])),
            PointerPlatform::Wayland
        );
        assert_eq!(
            linux_session(&env(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")])),
            PointerPlatform::Wayland
        );
        assert_eq!(
            linux_session(&env(&[("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")])),
            PointerPlatform::Readable
        );
        assert_eq!(
            linux_session(&env(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", ":1")])),
            PointerPlatform::Readable
        );
        assert_eq!(linux_session(&env(&[])), PointerPlatform::Unsupported);
        assert_eq!(
            linux_session(&env(&[("DISPLAY", "")])),
            PointerPlatform::Unsupported
        );
    }

    /// Neon review (#3286): a window shared through the Linux portal has no
    /// place, so the pointer is never read over it (Focus zoom would zoom on
    /// its middle); a screen is placed, and other systems keep their answer.
    #[test]
    fn a_shared_window_on_linux_has_no_pointer() {
        let selection = |screen: Option<&str>, window: Option<&str>| SourceSelection {
            cameras: Vec::new(),
            screen_id: screen.map(str::to_string),
            window_id: window.map(str::to_string),
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        let window = selection(None, Some("window:portal:window"));
        let screen = selection(Some("screen:portal:monitor"), None);
        assert_eq!(
            placed(PointerPlatform::Readable, true, Some(&window)),
            PointerPlatform::SharedWindow
        );
        assert_eq!(
            placed(PointerPlatform::Readable, true, Some(&screen)),
            PointerPlatform::Readable
        );
        assert_eq!(
            placed(PointerPlatform::Readable, false, Some(&window)),
            PointerPlatform::Readable
        );
        assert_eq!(
            placed(PointerPlatform::Wayland, true, Some(&window)),
            PointerPlatform::Wayland
        );
        assert_eq!(
            placed(PointerPlatform::Readable, true, None),
            PointerPlatform::Readable
        );
    }

    #[test]
    fn a_shared_monitor_is_placed_by_its_stream() {
        // The right-hand monitor of two 1920 x 1080 ones.
        let rect = portal_monitor_rect(Some((1920, 0)), Some((1920, 1080)), None).unwrap();
        assert_eq!(
            normalize_pointer(2880.0, 540.0, rect),
            Some(SourcePoint { x: 0.5, y: 0.5 })
        );
        // On the left monitor, the pointer is off the shared one.
        assert_eq!(normalize_pointer(960.0, 540.0, rect), None);
        // Without a position, only the whole root can be placed.
        assert_eq!(
            portal_monitor_rect(None, Some((1920, 1080)), Some((1920, 1080))),
            Some(PointerRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0
            })
        );
        assert_eq!(
            portal_monitor_rect(None, Some((1920, 1080)), Some((3840, 1080))),
            None
        );
        assert_eq!(portal_monitor_rect(Some((0, 0)), None, None), None);
        assert_eq!(
            portal_monitor_rect(Some((0, 0)), Some((0, 1080)), None),
            None
        );
    }
}

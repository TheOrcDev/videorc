//! Where the pointer is over the scene's captured screen or window, for Focus
//! zoom (plan 269 S1). Read once per render tick, and only while a zoom shows
//! or eases (`FocusZoomControl::tick`).
//!
//! - macOS: `CGEventGetLocation` of a fresh event (global points, top-left
//!   origin, no permission needed) against the display's `CGDisplayBounds`,
//!   or the window's `kCGWindowBounds`, which is looked up at most
//!   [`WINDOW_BOUNDS_REFRESH`] apart: a window moves rarely and the list
//!   lookup costs more than a tick should.
//! - Windows and Linux: not yet (plan 269 S6); the zoom is unavailable with
//!   `focus_zoom::PLATFORM_REASON`.

use crate::focus_zoom::SourcePoint;
use crate::protocol::SourceSelection;

/// Whether this platform can read the pointer for Focus zoom.
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "macos");

/// How long a window's looked-up bounds are trusted.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const WINDOW_BOUNDS_REFRESH: std::time::Duration = std::time::Duration::from_millis(250);

/// A rectangle in the same space as the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // read by macOS until S6
pub struct PointerRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The pointer as a point of the captured picture, or `None` when it is off
/// it (the zoom then holds where it was) or the rectangle is empty.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // read by macOS until S6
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

/// This tick's pointer over the selection's screen or window.
pub fn read_pointer(selection: &SourceSelection) -> Option<SourcePoint> {
    #[cfg(target_os = "macos")]
    {
        macos::read_pointer(selection)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = selection;
        None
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

    use super::{PointerRect, WINDOW_BOUNDS_REFRESH, normalize_pointer};
    use crate::focus_zoom::SourcePoint;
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

    /// `kCGWindowListOptionIncludingWindow`: just the window named.
    const INCLUDING_WINDOW: u32 = 1 << 3;

    thread_local! {
        static WINDOW_BOUNDS: RefCell<Option<(u32, Instant, Option<PointerRect>)>> =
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

    fn lookup_window_rect(window_id: u32) -> Option<PointerRect> {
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
                let bounds: Option<Retained<AnyObject>> = msg_send![
                    &*window,
                    objectForKey: &*NSString::from_str("kCGWindowBounds")
                ];
                let bounds = bounds?;
                Some(PointerRect {
                    x: number(&bounds, "X")?,
                    y: number(&bounds, "Y")?,
                    width: number(&bounds, "Width")?,
                    height: number(&bounds, "Height")?,
                })
            }
        })
    }

    fn window_rect(window_id: u32) -> Option<PointerRect> {
        let now = Instant::now();
        WINDOW_BOUNDS.with_borrow_mut(|cache| {
            if let Some((id, at, rect)) = *cache
                && id == window_id
                && now.saturating_duration_since(at) < WINDOW_BOUNDS_REFRESH
            {
                return rect;
            }
            let rect = lookup_window_rect(window_id);
            *cache = Some((window_id, now, rect));
            rect
        })
    }

    pub(super) fn read_pointer(selection: &SourceSelection) -> Option<SourcePoint> {
        let rect = if let Some(window_id) = selection
            .window_id
            .as_deref()
            .and_then(parse_screencapturekit_window_id)
        {
            window_rect(window_id)?
        } else {
            let display_id = selection
                .screen_id
                .as_deref()
                .and_then(parse_screencapturekit_display_id)?;
            display_rect(display_id)
        };
        let (x, y) = pointer_location()?;
        normalize_pointer(x, y, rect)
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
}

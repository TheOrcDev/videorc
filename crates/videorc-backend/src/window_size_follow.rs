//! A shared window's capture keeps the window's size (W117, macOS).
//!
//! ScreenCaptureKit draws a window into a frame of the size the capture was
//! given. It fits the window in from the top left and leaves the rest of the
//! frame empty. The size was only ever set when sharing started, so a window
//! resized after that was recorded too small, with a strip below or beside it.
//!
//! Every frame says how large its window is. When that changes, the capture
//! thread waits until the window keeps its size, asks the window server for it
//! and gives the running stream a frame of that size, as a display's new
//! resolution does (plan 213 F2).

use std::time::Duration;

use crate::protected_windows::Rect;

/// How long a window must keep its size before the capture takes it. Someone
/// dragging an edge changes it with every frame, and each change of the stream
/// costs an update.
pub(crate) const WINDOW_SIZE_SETTLE: Duration = Duration::from_millis(200);

/// The window in one frame, as ScreenCaptureKit reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ReportedWindow {
    /// Its size on the screen, in points.
    width: f64,
    height: f64,
    /// Its display's pixels per point.
    pixels_per_point: f64,
}

impl ReportedWindow {
    /// `content` is where the window sits in the frame, in points, drawn at
    /// `content_scale` of its size on the screen. `None` for a report no size
    /// can be read from.
    pub(crate) fn new(content: Rect, content_scale: f64, pixels_per_point: f64) -> Option<Self> {
        let (width, height) = (content.2 / content_scale, content.3 / content_scale);
        let readable = [width, height, pixels_per_point]
            .iter()
            .all(|value| value.is_finite() && *value > 0.0);
        readable.then_some(Self {
            width,
            height,
            pixels_per_point,
        })
    }

    fn same_size(self, other: Self) -> bool {
        (self.width - other.width).abs() < 0.5
            && (self.height - other.height).abs() < 0.5
            && self.pixels_per_point == other.pixels_per_point
    }
}

/// Which frame's window the capture last looked at.
#[derive(Debug, Default)]
pub(crate) struct WindowSizeWatch {
    seen: Option<(u64, ReportedWindow)>,
}

impl WindowSizeWatch {
    /// Whether the capture must look at its window's size again. True for the
    /// first frame of every capture `generation` too: the window may have been
    /// resized between the listing the capture was sized from and that frame.
    pub(crate) fn changed(&mut self, generation: u64, window: Option<ReportedWindow>) -> bool {
        let Some(window) = window else {
            return false;
        };
        let known = self
            .seen
            .is_some_and(|(at, seen)| at == generation && seen.same_size(window));
        if !known {
            self.seen = Some((generation, window));
        }
        !known
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How ScreenCaptureKit reports a window of `window` points on a 2x display
    /// in a frame of `frame` pixels: fitted in, never enlarged (measured on
    /// macOS 26.5.1, #3353).
    fn report(window: (f64, f64), frame: (f64, f64)) -> Option<ReportedWindow> {
        let fit = (frame.0 / 2.0 / window.0)
            .min(frame.1 / 2.0 / window.1)
            .min(1.0);
        ReportedWindow::new((0.0, 0.0, window.0 * fit, window.1 * fit), fit, 2.0)
    }

    #[test]
    fn every_resize_is_seen_once() {
        let frame = (1580.0, 1080.0);
        let mut watch = WindowSizeWatch::default();
        assert!(watch.changed(1, report((960.0, 656.0), frame)));
        // Lower, smaller, back, then the same shape at twice the size: that one
        // changes nothing but the scale.
        for window in [
            (960.0, 624.0),
            (640.0, 392.0),
            (960.0, 624.0),
            (1920.0, 1248.0),
            (1920.0, 1247.0),
        ] {
            assert!(watch.changed(1, report(window, frame)), "{window:?}");
            assert!(!watch.changed(1, report(window, frame)), "{window:?}");
        }
    }

    #[test]
    fn a_new_frame_size_is_no_new_window_size() {
        let mut watch = WindowSizeWatch::default();
        assert!(watch.changed(1, report((640.0, 392.0), (1580.0, 1080.0))));
        assert!(!watch.changed(1, report((640.0, 392.0), (1280.0, 784.0))));
        assert!(!watch.changed(1, report((640.0, 392.0), (640.0, 392.0))));
    }

    #[test]
    fn the_first_frame_after_a_switch_is_looked_at() {
        let window = report((960.0, 624.0), (1580.0, 1080.0));
        let mut watch = WindowSizeWatch::default();
        assert!(watch.changed(1, window));
        assert!(watch.changed(2, window));
        assert!(!watch.changed(2, window));
    }

    #[test]
    fn another_displays_scale_is_a_new_size() {
        let on = |scale| ReportedWindow::new((0.0, 0.0, 640.0, 392.0), 1.0, scale);
        let mut watch = WindowSizeWatch::default();
        assert!(watch.changed(1, on(2.0)));
        assert!(watch.changed(1, on(1.0)));
    }

    #[test]
    fn a_report_without_a_size_changes_nothing() {
        let mut watch = WindowSizeWatch::default();
        for (content, scale, pixels) in [
            ((0.0, 0.0, 640.0, 392.0), 0.0, 2.0),
            ((0.0, 0.0, 640.0, 392.0), f64::NAN, 2.0),
            ((0.0, 0.0, 640.0, 392.0), 1.0, 0.0),
            ((0.0, 0.0, 0.0, 392.0), 1.0, 2.0),
        ] {
            let window = ReportedWindow::new(content, scale, pixels);
            assert_eq!(window, None);
            assert!(!watch.changed(1, window));
        }
    }
}

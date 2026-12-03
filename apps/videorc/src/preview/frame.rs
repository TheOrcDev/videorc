//! The floating Preview window's remembered state (P1549, P132): Electron's
//! `preview-window.json` on the core's rules (`desktop::window_frames`).
//!
//! - **frame**: the floating window's last windowed frame, clamped back on
//!   screen when it opens. A docked placement is never saved.
//! - **mode** and **open**: a Preview left floating floats again at launch
//!   (`restorePreviewWindowOnLaunch`, `initialPreviewWindowMode`: a saved
//!   mode wins; without one an install that ran before floats and a new one
//!   docks). Show here docks it. Close Preview, closing the window, or
//!   Window → Preview closes it (P131, P1506, `open: false`): the Studio
//!   says so, and the next launch opens it closed, docked or floating.
//! - **alwaysOnTop**: Keep on top of other apps, off unless turned on.
//!
//! Smoke and probe runs neither restore nor save (`persistence_enabled`);
//! Keep on top still holds for the session there, in memory, so a smoke
//! toggles it as a real run does. Electron's own keys in the file are kept.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window, WindowBounds, px, size};
use serde_json::{Map, Value};
use videorc_app_core::desktop::window_frames::{
    PREVIEW_WINDOW_PREFS_FILE, PreviewWindowPrefs, Rect, WindowPrefsFile,
    clamp_restored_frame_to_work_area, close_prefs, persistence_enabled,
};
use videorc_app_core::{Level, Logger};

use crate::app::frames::{bounds_of, displays, rect_of};

/// Electron's Preview window: 960×568 at first, at least 320×208.
pub const DEFAULT_WIDTH: f32 = 960.;
pub const DEFAULT_HEIGHT: f32 = 568.;
pub const MIN_WIDTH: f32 = 320.;
pub const MIN_HEIGHT: f32 = 208.;

/// `initialPreviewWindowMode` and `restorePreviewWindowOnLaunch`: whether a
/// launch opens the Preview in its own window.
pub fn floats_at_launch(prefs: &PreviewWindowPrefs) -> bool {
    starts_floating(prefs) && prefs.restore_on_launch()
}

/// A Preview left closed (`open: false`): the launch shows it closed, as
/// Electron's Studio does when `restorePreviewWindowOnLaunch` opens
/// nothing, docked or floating.
pub fn closed_at_launch(prefs: &PreviewWindowPrefs) -> bool {
    !prefs.restore_on_launch()
}

/// The mode a launch starts in (`initialPreviewWindowMode`): a saved mode
/// wins; without one an install that ran before floats and a new one docks.
pub fn starts_floating(prefs: &PreviewWindowPrefs) -> bool {
    match prefs.mode.as_deref() {
        Some("floating") => true,
        Some("docked") => false,
        _ => prefs.existing_install,
    }
}

/// The Preview window's file, and the last windowed frame it had.
#[derive(Clone)]
pub struct PreviewFrame {
    inner: Rc<RefCell<Inner>>,
}

struct Inner {
    prefs: WindowPrefsFile,
    logger: Logger,
    last: Option<Rect>,
    /// Keep on top while the file is off (a smoke run): this session's
    /// choice, so the switch reads back what it was set to.
    session_on_top: bool,
}

impl PreviewFrame {
    pub fn new(user_data_dir: &Path, logger: Logger) -> Self {
        let enabled = persistence_enabled(|name| std::env::var(name).ok());
        Self::with_file(
            WindowPrefsFile::new(user_data_dir, PREVIEW_WINDOW_PREFS_FILE, enabled),
            logger,
        )
    }

    fn with_file(prefs: WindowPrefsFile, logger: Logger) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Inner {
                prefs,
                logger,
                last: None,
                session_on_top: false,
            })),
        }
    }

    fn load(&self) -> PreviewWindowPrefs {
        PreviewWindowPrefs::from_json(&self.inner.borrow().prefs.load())
    }

    /// Whether this launch floats the Preview (never in a smoke run).
    pub fn floats_at_launch(&self) -> bool {
        self.inner.borrow().prefs.enabled() && floats_at_launch(&self.load())
    }

    /// Whether this launch shows the Preview closed (never in a smoke run).
    pub fn closed_at_launch(&self) -> bool {
        self.inner.borrow().prefs.enabled() && closed_at_launch(&self.load())
    }

    /// Whether a Preview closed at launch opens again in its own window.
    pub fn reopens_floating(&self) -> bool {
        starts_floating(&self.load())
    }

    /// Keep on top of other apps: saved, or this session's while the file
    /// is off.
    pub fn always_on_top(&self) -> bool {
        let inner = self.inner.borrow();
        if !inner.prefs.enabled() {
            return inner.session_on_top;
        }
        drop(inner);
        self.load().always_on_top
    }

    pub fn set_always_on_top(&self, on: bool) {
        self.inner.borrow_mut().session_on_top = on;
        let mut patch = Map::new();
        patch.insert("alwaysOnTop".into(), Value::Bool(on));
        self.write(patch);
    }

    /// The frame the window opens at: the one it last had (this run, or
    /// saved), on screen; else 960×568 in the middle. Opening says the
    /// Preview floats.
    pub fn opening(&self, cx: &App) -> Bounds<Pixels> {
        let saved = self.load().frame;
        let mut patch = Map::new();
        patch.insert("open".into(), Value::Bool(true));
        patch.insert("mode".into(), Value::from("floating"));
        self.write(patch);
        let inner = self.inner.borrow();
        let Some(remembered) = inner.last.or(saved) else {
            return Bounds::centered(None, size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)), cx);
        };
        let frame = clamp_restored_frame_to_work_area(
            remembered,
            (f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT)),
            &displays(cx),
        );
        inner.logger.log(
            Level::Info,
            &format!("[windows] preview frame restored: {frame:?} (saved {remembered:?})"),
        );
        bounds_of(frame)
    }

    /// The window moved or resized; only a windowed frame counts.
    pub fn moved(&self, window: &Window) {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else {
            return;
        };
        let frame = rect_of(bounds);
        if frame.width > 0.0 && frame.height > 0.0 {
            self.inner.borrow_mut().last = Some(frame);
        }
    }

    /// Show here: the Preview is docked and open, and the floating frame it
    /// had is kept for next time.
    pub fn docked(&self) {
        let mut patch = self.frame_patch();
        patch.insert("mode".into(), Value::from("docked"));
        patch.insert("open".into(), Value::Bool(true));
        self.write(patch);
    }

    /// Close Preview, or the window closed by hand (P131): the frame it had
    /// and `open: false` (`previewWindowClosePrefs`); the mode stays.
    pub fn closed(&self) {
        let last = self.inner.borrow().last;
        self.write(close_prefs(last, false));
    }

    /// The app quits with the Preview floating: its frame is saved, and
    /// `open` and `mode` stay, so the next launch floats it again.
    pub fn quitting(&self) {
        self.write(self.frame_patch());
    }

    fn frame_patch(&self) -> Map<String, Value> {
        let mut patch = Map::new();
        if let Some(frame) = self.inner.borrow().last {
            patch.insert("frame".into(), frame.to_json());
        }
        patch
    }

    fn write(&self, patch: Map<String, Value>) {
        if patch.is_empty() {
            return;
        }
        let inner = self.inner.borrow();
        if let Err(error) = inner.prefs.save(patch) {
            inner.logger.log(
                Level::Warn,
                &format!(
                    "[windows] the preview frame was not saved to {}: {error}",
                    inner.prefs.path().display()
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prefs(value: Value) -> PreviewWindowPrefs {
        PreviewWindowPrefs::from_json(value.as_object().unwrap())
    }

    #[test]
    fn a_saved_mode_wins_and_a_new_install_docks() {
        assert!(floats_at_launch(&prefs(json!({ "mode": "floating" }))));
        assert!(!floats_at_launch(&prefs(json!({ "mode": "docked" }))));
        assert!(!floats_at_launch(&prefs(json!({}))));
        // An install that ran before, with no mode saved, floats.
        assert!(floats_at_launch(&prefs(json!({ "alwaysOnTop": false }))));
    }

    /// The switch sends the opposite of what it reads (`Switch::checked`
    /// is `always_on_top`), so a file that forgets makes every press "on".
    fn press(frame: &PreviewFrame) -> bool {
        let on = !frame.always_on_top();
        frame.set_always_on_top(on);
        on
    }

    #[test]
    fn keep_on_top_holds_for_the_session_when_the_file_is_off() {
        let dir = std::env::temp_dir().join(format!("videorc-frame-test-{}", std::process::id()));
        // A smoke run: the file reads nothing and writes nothing.
        let off = PreviewFrame::with_file(
            WindowPrefsFile::new(&dir, PREVIEW_WINDOW_PREFS_FILE, false),
            Logger::silent(),
        );
        assert!(!off.always_on_top());
        // On, off, on: add, remove, add, as a real run sends.
        assert_eq!([press(&off), press(&off), press(&off)], [true, false, true]);
        assert!(off.always_on_top());
        assert!(
            !dir.join(PREVIEW_WINDOW_PREFS_FILE).exists(),
            "nothing written"
        );
    }

    #[test]
    fn keep_on_top_is_saved_when_the_file_is_on() {
        let dir = std::env::temp_dir().join(format!("videorc-frame-on-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let on = PreviewFrame::with_file(
            WindowPrefsFile::new(&dir, PREVIEW_WINDOW_PREFS_FILE, true),
            Logger::silent(),
        );
        assert_eq!([press(&on), press(&on), press(&on)], [true, false, true]);
        // A new frame on the same file reads the saved choice.
        let again = PreviewFrame::with_file(
            WindowPrefsFile::new(&dir, PREVIEW_WINDOW_PREFS_FILE, true),
            Logger::silent(),
        );
        assert!(again.always_on_top());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_preview_closed_by_hand_stays_closed() {
        let closed = prefs(json!({ "mode": "floating", "open": false }));
        assert!(!floats_at_launch(&closed));
        assert!(closed_at_launch(&closed));
        assert!(starts_floating(&closed));
        let docked = prefs(json!({ "mode": "docked", "open": false }));
        assert!(closed_at_launch(&docked));
        assert!(!starts_floating(&docked));
        assert!(!closed_at_launch(&prefs(json!({ "mode": "floating" }))));
    }
}

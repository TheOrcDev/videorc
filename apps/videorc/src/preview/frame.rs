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
//! - **gpuiAdopted**: this app's mark, on every write. On every platform the
//!   first launch over an Electron profile (a file without it) reads Electron's
//!   mode-less state as docked, as the streamer last saw it
//!   (`electron_preview_crossover_patch`, plan 260 S5.0-X-LINUX, Q251).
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
    PREVIEW_GPUI_MARK_KEY, PREVIEW_WINDOW_PREFS_FILE, PreviewWindowPrefs, Rect, WindowPrefsFile,
    clamp_restored_frame_to_work_area, close_prefs, electron_preview_crossover_patch,
    persistence_enabled,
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
        Self::open(user_data_dir, enabled, logger)
    }

    fn open(user_data_dir: &Path, enabled: bool, logger: Logger) -> Self {
        let frame = Self::with_file(
            WindowPrefsFile::new(user_data_dir, PREVIEW_WINDOW_PREFS_FILE, enabled),
            logger,
        );
        // Plan 260 S5.0-X-LINUX / Q251: every platform crosses over onto
        // Electron's profile (updater on macOS/Windows, manual on Linux)
        // before anything reads the mode.
        frame.adopt_electron_state();
        frame
    }

    /// The first launch over an Electron profile: Electron's mode-less
    /// Preview state reads as docked, as the streamer last saw it
    /// (`electron_preview_crossover_patch`). A file this app wrote carries
    /// its mark and is never touched; a smoke run's file is off.
    pub fn adopt_electron_state(&self) {
        let inner = self.inner.borrow();
        if !inner.prefs.enabled() {
            return;
        }
        let current = match inner.prefs.try_load() {
            Ok(current) => current,
            Err(error) => {
                inner.logger.log(
                    Level::Warn,
                    &format!("[windows] Electron's preview state was not read: {error}"),
                );
                return;
            }
        };
        let Some(patch) = electron_preview_crossover_patch(&current) else {
            return;
        };
        let docked = patch.contains_key("mode");
        drop(inner);
        self.write(patch);
        self.inner.borrow().logger.log(
            Level::Info,
            &format!(
                "[windows] first launch over an Electron profile: its Preview state {}",
                if docked {
                    "had no mode and reads as docked"
                } else {
                    "keeps the mode the streamer chose"
                }
            ),
        );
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
        self.opened_floating();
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

    /// The Preview opened in its own window: open, floating.
    fn opened_floating(&self) {
        let mut patch = Map::new();
        patch.insert("open".into(), Value::Bool(true));
        patch.insert("mode".into(), Value::from("floating"));
        self.write(patch);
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

    /// Every write carries this app's mark, so the crossover above never
    /// reads a state this app wrote as Electron's.
    fn write(&self, mut patch: Map<String, Value>) {
        if patch.is_empty() {
            return;
        }
        patch.insert(PREVIEW_GPUI_MARK_KEY.into(), Value::Bool(true));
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

    fn frame_over(dir: &Path, enabled: bool) -> PreviewFrame {
        PreviewFrame::with_file(
            WindowPrefsFile::new(dir, PREVIEW_WINDOW_PREFS_FILE, enabled),
            Logger::silent(),
        )
    }

    fn saved(dir: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(PREVIEW_WINDOW_PREFS_FILE)).unwrap())
            .unwrap()
    }

    #[test]
    fn the_first_launch_over_electrons_docked_preview_docks_it() {
        let dir = std::env::temp_dir().join(format!("videorc-frame-xover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PREVIEW_WINDOW_PREFS_FILE);
        // Electron's new install, its Preview docked: no mode on disk.
        std::fs::write(&file, r#"{"open":true}"#).unwrap();
        let frame = frame_over(&dir, true);
        assert!(frame.floats_at_launch(), "Electron's own rule floats it");
        frame.adopt_electron_state();
        assert!(!frame.floats_at_launch());
        assert!(!frame.reopens_floating());
        assert_eq!(
            saved(&dir),
            json!({ "open": true, "mode": "docked", "gpuiAdopted": true })
        );
        // Once: the streamer pops it out in this app, and the next launch
        // keeps that, with no second read as docked.
        frame.opened_floating();
        frame.adopt_electron_state();
        assert!(frame.floats_at_launch());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_state_this_app_wrote_is_never_read_as_electrons() {
        let dir = std::env::temp_dir().join(format!("videorc-frame-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PREVIEW_WINDOW_PREFS_FILE);
        // A new install of this app: nothing to adopt, and its first write
        // (Keep on top, before any mode) carries the mark.
        let frame = frame_over(&dir, true);
        frame.adopt_electron_state();
        assert!(!file.exists());
        frame.set_always_on_top(true);
        frame.closed();
        let own = saved(&dir);
        assert_eq!(own["gpuiAdopted"], json!(true));
        assert_eq!(own.get("mode"), None);
        frame.adopt_electron_state();
        assert_eq!(saved(&dir), own, "this app's mode-less state is untouched");
        // A mode the streamer chose in Electron stays; only the mark lands.
        std::fs::write(&file, r#"{"open":true,"mode":"floating"}"#).unwrap();
        frame.adopt_electron_state();
        assert_eq!(
            saved(&dir),
            json!({ "open": true, "mode": "floating", "gpuiAdopted": true })
        );
        assert!(frame.floats_at_launch());
        // A smoke run's file is off: nothing read, nothing written.
        std::fs::write(&file, r#"{"open":true}"#).unwrap();
        frame_over(&dir, false).adopt_electron_state();
        assert_eq!(saved(&dir), json!({ "open": true }));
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

    #[test]
    fn launch_adopts_electrons_mode_less_prefs_once_and_keeps_later_float() {
        let dir =
            std::env::temp_dir().join(format!("videorc-frame-open-adopt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PREVIEW_WINDOW_PREFS_FILE);

        // Electron profile with no saved mode, plus a remembered floating frame
        // and alwaysOnTop flag: launch adopts it to docked once and keeps the rest.
        std::fs::write(
            &file,
            r#"{"open":true,"alwaysOnTop":true,"frame":{"x":120,"y":90,"width":800,"height":478}}"#,
        )
        .unwrap();
        let launch_1 = PreviewFrame::open(&dir, true, Logger::silent());
        assert!(!launch_1.floats_at_launch());
        assert!(!launch_1.closed_at_launch());
        assert!(!launch_1.reopens_floating());
        assert!(launch_1.always_on_top());
        assert_eq!(
            saved(&dir),
            json!({
                "open": true,
                "alwaysOnTop": true,
                "frame": { "x": 120, "y": 90, "width": 800, "height": 478 },
                "mode": "docked",
                "gpuiAdopted": true
            })
        );

        // Relaunching while already adopted leaves docked and untouched.
        let launch_2 = PreviewFrame::open(&dir, true, Logger::silent());
        assert!(!launch_2.floats_at_launch());
        assert_eq!(
            saved(&dir),
            json!({
                "open": true,
                "alwaysOnTop": true,
                "frame": { "x": 120, "y": 90, "width": 800, "height": 478 },
                "mode": "docked",
                "gpuiAdopted": true
            })
        );

        // Streamer pops Preview out after adoption; the next launch floats it
        // and never undocks it.
        launch_2.opened_floating();
        let launch_3 = PreviewFrame::open(&dir, true, Logger::silent());
        assert!(launch_3.floats_at_launch());
        assert!(launch_3.reopens_floating());
        assert_eq!(
            saved(&dir),
            json!({
                "open": true,
                "alwaysOnTop": true,
                "frame": { "x": 120, "y": 90, "width": 800, "height": 478 },
                "mode": "floating",
                "gpuiAdopted": true
            })
        );

        // A closed, mode-less Electron profile stays closed and reopens docked.
        std::fs::write(&file, r#"{"open":false}"#).unwrap();
        let closed_launch = PreviewFrame::open(&dir, true, Logger::silent());
        assert!(!closed_launch.floats_at_launch());
        assert!(closed_launch.closed_at_launch());
        assert!(!closed_launch.reopens_floating());
        assert_eq!(
            saved(&dir),
            json!({ "open": false, "mode": "docked", "gpuiAdopted": true })
        );

        // An Electron profile where the streamer explicitly floated stays floating.
        std::fs::write(&file, r#"{"open":true,"mode":"floating"}"#).unwrap();
        let floating_launch = PreviewFrame::open(&dir, true, Logger::silent());
        assert!(floating_launch.floats_at_launch());
        assert_eq!(
            saved(&dir),
            json!({ "open": true, "mode": "floating", "gpuiAdopted": true })
        );

        // Already-adopted mode-less prefs written by GPUI are never touched.
        std::fs::write(&file, r#"{"open":false,"gpuiAdopted":true}"#).unwrap();
        let _ = PreviewFrame::open(&dir, true, Logger::silent());
        assert_eq!(saved(&dir), json!({ "open": false, "gpuiAdopted": true }));

        // Disabled persistence (smoke run) neither adopts nor writes.
        std::fs::write(&file, r#"{"open":true}"#).unwrap();
        let smoke_launch = PreviewFrame::open(&dir, false, Logger::silent());
        assert!(!smoke_launch.floats_at_launch());
        assert_eq!(saved(&dir), json!({ "open": true }));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}

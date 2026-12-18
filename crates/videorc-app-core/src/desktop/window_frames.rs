//! Saved window frames (plan 260 S2.6a), from videorc-rust's
//! `app_windows` (plan 220 S2.6c), as Electron main keeps them:
//!
//! - [`Rect`] and [`Display`]: frames in points, top-left origin of the
//!   primary display (Electron's `Rectangle`, whole points on disk).
//! - [`clamp_frame_to_work_area`] (`clampFrameToWorkArea`): a remembered
//!   frame comes back inside the display it overlaps most, no larger than
//!   its work area (a display unplugged, a window parked at an edge).
//! - [`WindowPrefsFile`]: one window's JSON file in the data directory,
//!   merged the way `savePreviewWindowPrefs` merges it (keys this app does
//!   not know are kept): Electron's `preview-window.json` and
//!   `comments-window.json`, and the main window's `main-window.json`
//!   (videorc-rust's own: Electron opens the main window at 1180x780 every
//!   launch). Smoke and probe runs neither read nor write them
//!   ([`persistence_enabled`]).
//! - [`PreviewWindowPrefs`] and [`close_prefs`]: the detached Preview's
//!   remembered state, for its window (L1); [`electron_preview_crossover_patch`]:
//!   Electron's mode-less state read as docked once, at the crossover on every
//!   platform (plan 260 Q251).
//! - [`conform_content_to_aspect`] and [`preview_min_content_size`]: the
//!   floating Preview follows the output's aspect (a vertical preset makes
//!   it portrait), as Electron's `applyPreviewWindowAspect` does.
//!
//! Hide from stream is `desktop::capture_protection`'s; Keep on top's
//! levels are the platform's (`apps/videorc/src/platform/`). Pure data and
//! files: the app applies them to its windows.

use std::path::{Path, PathBuf};

use serde_json::{Map, Number, Value, json};

// --- frames ---

/// A window frame in points, top-left origin (Electron's `Rectangle`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn right(&self) -> f64 {
        self.x + self.width
    }

    fn bottom(&self) -> f64 {
        self.y + self.height
    }

    fn intersection_area(&self, other: &Rect) -> f64 {
        let width = self.right().min(other.right()) - self.x.max(other.x);
        let height = self.bottom().min(other.bottom()) - self.y.max(other.y);
        if width > 0.0 && height > 0.0 {
            width * height
        } else {
            0.0
        }
    }

    /// The distance from a point to this rect (0 inside).
    fn distance_to(&self, x: f64, y: f64) -> f64 {
        let dx = (self.x - x).max(0.0).max(x - self.right());
        let dy = (self.y - y).max(0.0).max(y - self.bottom());
        (dx * dx + dy * dy).sqrt()
    }

    /// A saved frame, or `None` when the value is not one (missing, not
    /// finite, empty).
    pub fn from_json(value: &Value) -> Option<Rect> {
        let number = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
        };
        let rect = Rect::new(
            number("x")?,
            number("y")?,
            number("width")?,
            number("height")?,
        );
        (rect.width > 0.0 && rect.height > 0.0).then_some(rect)
    }

    /// Electron's `Rectangle`: whole points.
    pub fn to_json(self) -> Value {
        let whole = |v: f64| Value::Number(Number::from(v.round() as i64));
        json!({
            "x": whole(self.x),
            "y": whole(self.y),
            "width": whole(self.width),
            "height": whole(self.height),
        })
    }
}

/// One display: its bounds and its work area (without the menu bar and
/// the Dock), points, top-left origin of the primary display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub bounds: Rect,
    pub work_area: Rect,
}

/// `screen.getDisplayMatching`: the display the frame overlaps most, or the
/// one nearest its centre when it overlaps none.
pub fn display_matching<'a>(frame: &Rect, displays: &'a [Display]) -> Option<&'a Display> {
    let best = displays
        .iter()
        .map(|display| (display, frame.intersection_area(&display.bounds)))
        .filter(|(_, area)| *area > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(display, _)| display);
    best.or_else(|| {
        let cx = frame.x + frame.width / 2.0;
        let cy = frame.y + frame.height / 2.0;
        displays.iter().min_by(|a, b| {
            a.bounds
                .distance_to(cx, cy)
                .total_cmp(&b.bounds.distance_to(cx, cy))
        })
    })
}

/// `clampFrameToWorkArea`: a remembered frame can be off screen (a display
/// unplugged, a window parked at an edge); it comes back no larger than the
/// matching display's work area and inside it. With no display known the
/// frame is kept.
pub fn clamp_frame_to_work_area(frame: Rect, displays: &[Display]) -> Rect {
    let Some(display) = display_matching(&frame, displays) else {
        return frame;
    };
    let area = display.work_area;
    let width = frame.width.min(area.width);
    let height = frame.height.min(area.height);
    Rect {
        width,
        height,
        x: frame.x.max(area.x).min(area.right() - width),
        y: frame.y.max(area.y).min(area.bottom() - height),
    }
}

/// Clamp a window's minimum size to `work_area` so high display scaling (for
/// example 225% on 1440p, leaving ~600 logical px of work-area height) never
/// lets the OS minimum-size constraint push a window larger than the screen.
pub fn clamp_min_size_to_work_area(min_size: (f64, f64), work_area: Rect) -> (f64, f64) {
    (
        min_size.0.min(work_area.width).max(1.0),
        min_size.1.min(work_area.height).max(1.0),
    )
}

/// Effective minimum size for a window at `frame`, clamped to the matching
/// display's work area (or kept as-is when no display is known).
pub fn min_size_for_frame(frame: Rect, min_size: (f64, f64), displays: &[Display]) -> (f64, f64) {
    let Some(display) = display_matching(&frame, displays) else {
        return min_size;
    };
    clamp_min_size_to_work_area(min_size, display.work_area)
}

/// Center a newly opened window inside `work_area` (minus the taskbar/dock),
/// keeping at least `min_size` whenever the work area fits it and clamping to
/// `work_area` at every display scale.
pub fn centered_frame_in_work_area(
    desired: (f64, f64),
    min_size: (f64, f64),
    work_area: Rect,
) -> Rect {
    let (min_w, min_h) = clamp_min_size_to_work_area(min_size, work_area);
    let width = desired.0.max(min_w).min(work_area.width).max(1.0);
    let height = desired.1.max(min_h).min(work_area.height).max(1.0);
    Rect {
        x: work_area.x + ((work_area.width - width) / 2.0).max(0.0),
        y: work_area.y + ((work_area.height - height) / 2.0).max(0.0),
        width,
        height,
    }
}

/// What a window's frame (title bar and borders) takes around its content,
/// in the same logical pixels as a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameInsets {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl FrameInsets {
    /// GPUI on Windows (gpui-pre-windows 0.3.14, `calculate_window_rect`)
    /// takes a window's bounds as its client area and grows the window
    /// rectangle by the frame's whole width and height split in half: half
    /// to the left and top, the rest to the right and bottom. So content
    /// placed at the work area's top edge put the title bar above the screen
    /// and the bottom edge behind the taskbar (W199, a 1280×800 display).
    pub fn split_evenly(width: f64, height: f64) -> Self {
        let left = (width / 2.0).floor();
        let top = (height / 2.0).floor();
        Self {
            left,
            top,
            right: width - left,
            bottom: height - top,
        }
    }
}

/// The part of `work_area` a window's content may fill when its frame
/// (`insets`) must stay inside `work_area` too.
pub fn content_area_inside_frame(work_area: Rect, insets: FrameInsets) -> Rect {
    Rect {
        x: work_area.x + insets.left,
        y: work_area.y + insets.top,
        width: (work_area.width - insets.left - insets.right).max(1.0),
        height: (work_area.height - insets.top - insets.bottom).max(1.0),
    }
}

/// Clamp a restored frame to the matching display's work area while preserving
/// at least `min_size` whenever the work area has room.
pub fn clamp_restored_frame_to_work_area(
    frame: Rect,
    min_size: (f64, f64),
    displays: &[Display],
) -> Rect {
    let Some(display) = display_matching(&frame, displays) else {
        return frame;
    };
    let area = display.work_area;
    let (min_w, min_h) = clamp_min_size_to_work_area(min_size, area);
    let width = frame.width.max(min_w).min(area.width).max(1.0);
    let height = frame.height.max(min_h).min(area.height).max(1.0);
    Rect {
        width,
        height,
        x: frame.x.max(area.x).min(area.right() - width),
        y: frame.y.max(area.y).min(area.bottom() - height),
    }
}

/// `conformPreviewWindowToAspect`: the floating Preview's content size for
/// the output's `ratio` (width / height). It keeps the width and derives
/// the video's height (plus `bar`, the strip above the video inside the
/// content); when that is taller than `room` (the most content height the
/// display's work area leaves), it takes `room` and derives the width.
/// `None` when the content already fits the ratio within a point, so an
/// unchanged aspect never resizes the window.
pub fn conform_content_to_aspect(
    content: (f64, f64),
    ratio: f64,
    bar: f64,
    room: f64,
) -> Option<(f64, f64)> {
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let (content_width, content_height) = content;
    let mut width = content_width;
    let mut height = (width / ratio).round() + bar;
    if room > bar && height > room {
        height = room;
        width = ((height - bar) * ratio).round();
    }
    if (height - content_height).abs() <= 1.0 && (width - content_width).abs() <= 1.0 {
        return None;
    }
    Some((width, height))
}

/// The floating Preview's least content size for the output's `ratio`
/// (Electron's `setMinimumSize(320, round(320 / ratio) + bar)`).
pub fn preview_min_content_size(ratio: f64, bar: f64) -> (f64, f64) {
    const MIN_WIDTH: f64 = 320.0;
    let ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        16.0 / 9.0
    };
    (MIN_WIDTH, (MIN_WIDTH / ratio).round() + bar)
}

/// The least content at `ratio` that is no smaller than `floor` either way:
/// the floating Preview's aspect lock on Windows, under the window's own
/// least size (GPUI's `window_min_size`), so the lock never fights it at the
/// smallest window (gap L3).
pub fn aspect_min_content(ratio: f64, floor: (f64, f64)) -> (f64, f64) {
    let ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        16.0 / 9.0
    };
    let width = floor.0.max(floor.1 * ratio).round();
    (width, (width / ratio).round())
}

/// The edge or corner a drag-resize moves (Windows' `WMSZ_*`, in
/// `WM_SIZING`'s `wParam`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizingEdge {
    Left,
    Right,
    Top,
    TopLeft,
    TopRight,
    Bottom,
    BottomLeft,
    BottomRight,
}

impl SizingEdge {
    /// `WMSZ_LEFT` (1) to `WMSZ_BOTTOMRIGHT` (8); anything else is `None`.
    pub fn from_wmsz(value: usize) -> Option<Self> {
        Some(match value {
            1 => Self::Left,
            2 => Self::Right,
            3 => Self::Top,
            4 => Self::TopLeft,
            5 => Self::TopRight,
            6 => Self::Bottom,
            7 => Self::BottomLeft,
            8 => Self::BottomRight,
            _ => return None,
        })
    }

    fn moves_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }

    fn moves_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }
}

/// A window's outer edges in device pixels (Windows' `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edges {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Electron's `setAspectRatio` on Windows (gap L3): the window a drag of
/// `edge` proposes, conformed so its content keeps `ratio` (width / height)
/// and is no smaller than `min_content`. `chrome` is the frame around the
/// content (the title bar and borders), in the same device pixels.
///
/// A side drag drives its own dimension; a corner follows whichever
/// dimension the pointer pulls further. The edges the drag doesn't move
/// stay where they are. Without a usable ratio the proposal stands.
pub fn aspect_sizing_edges(
    edge: SizingEdge,
    proposed: Edges,
    chrome: (i32, i32),
    ratio: f64,
    min_content: (i32, i32),
) -> Edges {
    if !ratio.is_finite() || ratio <= 0.0 {
        return proposed;
    }
    let width = f64::from((proposed.right - proposed.left - chrome.0).max(1));
    let height = f64::from((proposed.bottom - proposed.top - chrome.1).max(1));
    let (mut width, mut height) = match edge {
        SizingEdge::Left | SizingEdge::Right => (width, width / ratio),
        SizingEdge::Top | SizingEdge::Bottom => (height * ratio, height),
        _ if width / ratio >= height => (width, width / ratio),
        _ => (height * ratio, height),
    };
    let (min_width, min_height) = (f64::from(min_content.0), f64::from(min_content.1));
    if width < min_width {
        width = min_width;
        height = min_width / ratio;
    }
    if height < min_height {
        height = min_height;
        width = min_height * ratio;
    }
    let outer_width = width.round() as i32 + chrome.0;
    let outer_height = height.round() as i32 + chrome.1;
    let mut edges = proposed;
    if edge.moves_left() {
        edges.left = edges.right - outer_width;
    } else {
        edges.right = edges.left + outer_width;
    }
    if edge.moves_top() {
        edges.top = edges.bottom - outer_height;
    } else {
        edges.bottom = edges.top + outer_height;
    }
    edges
}

/// The frame around a window's content in device pixels, side by side:
/// Windows' outer `RECT` (`GetWindowRect`) less its client area on screen
/// (the title bar on top, the borders elsewhere).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameChrome {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl FrameChrome {
    pub fn width(self) -> i32 {
        self.left + self.right
    }

    pub fn height(self) -> i32 {
        self.top + self.bottom
    }
}

/// Windows' `content_resize` (gap L3), as macOS's: the window's new outer
/// edges for `content` (device pixels) with its top-left corner kept, then
/// moved back up or left as far as it takes to stay inside `work` (its
/// monitor's work area). Content larger than the work area leaves is
/// clamped to it, so the whole window, title bar to bottom edge, is always
/// on the screen.
pub fn place_content_in_work_area(
    outer: Edges,
    chrome: FrameChrome,
    content: (i32, i32),
    work: Edges,
) -> Edges {
    let width = (content.0.min(work.right - work.left - chrome.width())).max(1) + chrome.width();
    let height = (content.1.min(work.bottom - work.top - chrome.height())).max(1) + chrome.height();
    let left = outer.left.min(work.right - width).max(work.left);
    let top = outer.top.min(work.bottom - height).max(work.top);
    Edges {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// The aspect lock's least content, no taller than `room` (the content
/// height the work area leaves): a 9:16 lock's 569 pt minimum doesn't fit
/// a 1366x768 screen at 125 %, and a minimum that doesn't fit would push
/// the window off it (gap L3). `room` of 0 (unknown) keeps `min`.
pub fn fit_min_content_to_room(min: (f64, f64), ratio: f64, room: f64) -> (f64, f64) {
    if room.is_nan() || room <= 0.0 || min.1 <= room || !ratio.is_finite() || ratio <= 0.0 {
        return min;
    }
    let height = room.floor();
    ((height * ratio).floor(), height)
}

// --- the saved preferences ---

/// The Preview window's file (`previewWindowPrefsPath`).
pub const PREVIEW_WINDOW_PREFS_FILE: &str = "preview-window.json";
/// The main window's file (the Rust app's own; see the module docs).
pub const MAIN_WINDOW_PREFS_FILE: &str = "main-window.json";
/// The Stream Manager's file (`commentsWindowPrefsPath`), which holds its
/// Hide from stream switch.
pub const COMMENTS_WINDOW_PREFS_FILE: &str = "comments-window.json";
/// The Notes teleprompter's prefs and document (`notes-window.json`).
pub const NOTES_WINDOW_PREFS_FILE: &str = "notes-window.json";

/// `previewWindowAutoRestoreEnabled`: smoke and probe runs drive the
/// windows themselves, so they neither restore nor save (Electron's
/// switches, read the same way).
pub fn persistence_enabled(env: impl Fn(&str) -> Option<String>) -> bool {
    env("VIDEORC_DISABLE_AUTO_PREVIEW").as_deref() != Some("1")
        && env("VIDEORC_SMOKE_OUTPUT_DIR").is_none_or(|dir| dir.is_empty())
}

/// One window's JSON file in the data directory.
#[derive(Debug, Clone)]
pub struct WindowPrefsFile {
    path: PathBuf,
    enabled: bool,
}

impl WindowPrefsFile {
    /// `enabled` false (a smoke run) reads nothing and writes nothing.
    pub fn new(user_data_dir: &Path, name: &str, enabled: bool) -> Self {
        Self {
            path: user_data_dir.join(name),
            enabled,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The file's object; missing, unreadable or not an object reads as
    /// empty (`loadPreviewWindowPrefs`'s catch).
    pub fn load(&self) -> Map<String, Value> {
        self.try_load().unwrap_or_default()
    }

    /// Reads the file's JSON object, returning an error when an existing file
    /// cannot be read or parsed as a JSON object. A disabled or absent file
    /// returns an empty map.
    pub fn try_load(&self) -> Result<Map<String, Value>, String> {
        if !self.enabled {
            return Ok(Map::new());
        }
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => return Err(error.to_string()),
        };
        let value = serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())?;
        match value {
            Value::Object(map) => Ok(map),
            _ => Err("window prefs root is not a JSON object".to_string()),
        }
    }

    /// `{ ...load(), ...patch }`, written whole. Keys this app does not know
    /// (Electron's own) are kept. A disabled file writes nothing.
    pub fn save(&self, patch: Map<String, Value>) -> std::io::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let mut merged = self.load();
        merged.extend(patch);
        let text = serde_json::to_string(&Value::Object(merged)).map_err(std::io::Error::other)?;
        let tmp = self
            .path
            .with_extension(format!("json.tmp.{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        if let Err(error) = std::fs::rename(&tmp, &self.path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        Ok(())
    }
}

/// The Preview window's remembered state (`PreviewWindowPrefs`): the
/// FLOATING frame (a docked placement is never saved), Keep on top, the
/// open choice and the mode.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreviewWindowPrefs {
    pub frame: Option<Rect>,
    /// `prefs.alwaysOnTop === true`.
    pub always_on_top: bool,
    /// `open`; the launch restores the window unless it is `false`.
    pub open: Option<bool>,
    /// `"docked"` or `"floating"`, as saved.
    pub mode: Option<String>,
    /// Any remembered Preview state means this Mac ran Videorc before
    /// (`existingInstall: Object.keys(prefs).length > 0`).
    pub existing_install: bool,
}

impl PreviewWindowPrefs {
    pub fn from_json(prefs: &Map<String, Value>) -> Self {
        Self {
            frame: prefs.get("frame").and_then(Rect::from_json),
            always_on_top: prefs.get("alwaysOnTop") == Some(&Value::Bool(true)),
            open: prefs.get("open").and_then(Value::as_bool),
            mode: prefs
                .get("mode")
                .and_then(Value::as_str)
                .map(str::to_string),
            existing_install: !prefs.is_empty(),
        }
    }

    /// `restorePreviewWindowOnLaunch`: `prefs.open !== false`.
    pub fn restore_on_launch(&self) -> bool {
        self.open != Some(false)
    }
}

/// The GPUI app's mark in `preview-window.json` (plan 260 S5.0-X-LINUX, Q251):
/// every write of this app carries it, so a file without it was written by
/// Electron only, and [`electron_preview_crossover_patch`] runs once per
/// profile on every platform. Electron merges the file the same way
/// (`{ ...load(), ...patch }`), so a rollback to Electron keeps the mark.
pub const PREVIEW_GPUI_MARK_KEY: &str = "gpuiAdopted";

/// What the GPUI app writes the first time it opens an Electron profile's
/// `preview-window.json` (macOS, Windows, and Linux alike; plan 260 Q251), or
/// `None` when the file is not Electron's: absent or empty (a new install), or
/// already carrying [`PREVIEW_GPUI_MARK_KEY`] (a state this app wrote itself,
/// never touched).
///
/// Electron saves the mode only when the streamer presses Pop out or Show
/// here (`setPreviewWindowMode`); a new install opens its Preview docked and
/// writes just `{"open":true}` (measured on Warchief, 2026-12-05). Without
/// a mode, `initialPreviewWindowMode` reads any remembered state as an
/// install from before docking and floats it, so the GPUI app (on the same
/// rule, [`PreviewWindowPrefs::existing_install`]) popped the Preview out of
/// a Studio where the streamer last saw it docked. So the crossover reads a
/// missing (or unknown) mode as docked and saves that choice. A mode
/// Electron saved is the streamer's own and stays as it is.
pub fn electron_preview_crossover_patch(prefs: &Map<String, Value>) -> Option<Map<String, Value>> {
    if prefs.is_empty() || prefs.contains_key(PREVIEW_GPUI_MARK_KEY) {
        return None;
    }
    let mut patch = Map::new();
    patch.insert(PREVIEW_GPUI_MARK_KEY.into(), Value::Bool(true));
    let saved = prefs.get("mode").and_then(Value::as_str);
    if !matches!(saved, Some("docked" | "floating")) {
        patch.insert("mode".into(), Value::from("docked"));
    }
    Some(patch)
}

/// `previewWindowClosePrefs`: the frame the window had, and `open: false`
/// unless quitting closed it (a window quitting closes comes back).
pub fn close_prefs(frame: Option<Rect>, app_quitting: bool) -> Map<String, Value> {
    let mut patch = Map::new();
    if let Some(frame) = frame {
        patch.insert("frame".into(), frame.to_json());
    }
    if !app_quitting {
        patch.insert("open".into(), Value::Bool(false));
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f64, y: f64, width: f64, height: f64, menu: f64) -> Display {
        Display {
            bounds: Rect::new(x, y, width, height),
            work_area: Rect::new(x, y + menu, width, height - menu),
        }
    }

    /// W199: a 1280×800 display with a 48 px taskbar. The main window's
    /// content (1180×780 wanted, 960×660 at least) and GPUI's frame around it
    /// (16 × 39 at 96 DPI, split in half) both stay inside the work area.
    #[test]
    fn the_first_window_and_its_frame_fit_a_small_work_area() {
        let work_area = Rect::new(0.0, 0.0, 1280.0, 752.0);
        let insets = FrameInsets::split_evenly(16.0, 39.0);
        assert_eq!(
            insets,
            FrameInsets {
                left: 8.0,
                top: 19.0,
                right: 8.0,
                bottom: 20.0
            }
        );
        let content_area = content_area_inside_frame(work_area, insets);
        let content = centered_frame_in_work_area((1180.0, 780.0), (960.0, 660.0), content_area);
        assert_eq!(content, Rect::new(50.0, 19.0, 1180.0, 713.0));
        let window = Rect::new(
            content.x - insets.left,
            content.y - insets.top,
            content.width + insets.left + insets.right,
            content.height + insets.top + insets.bottom,
        );
        assert!(
            window.x >= work_area.x && window.y >= work_area.y,
            "{window:?}"
        );
        assert!(window.right() <= work_area.right(), "{window:?}");
        assert!(window.bottom() <= work_area.bottom(), "{window:?}");
        // Without the frame the content alone filled the work area: GPUI then
        // put the title bar 19 px above the screen's top edge.
        let unclamped = centered_frame_in_work_area((1180.0, 780.0), (960.0, 660.0), work_area);
        assert_eq!(unclamped.y - insets.top, -19.0);
    }

    /// A display with room keeps the wanted size, centred, and a work area
    /// smaller than the frame still leaves a positive content area.
    #[test]
    fn a_large_work_area_keeps_the_wanted_size_and_a_tiny_one_stays_positive() {
        let insets = FrameInsets::split_evenly(16.0, 39.0);
        let content_area = content_area_inside_frame(Rect::new(0.0, 0.0, 1920.0, 1032.0), insets);
        let content = centered_frame_in_work_area((1180.0, 780.0), (960.0, 660.0), content_area);
        assert_eq!((content.width, content.height), (1180.0, 780.0));
        assert_eq!(content.x, 8.0 + (1904.0 - 1180.0) / 2.0);
        let tiny = content_area_inside_frame(Rect::new(0.0, 0.0, 10.0, 20.0), insets);
        assert_eq!((tiny.width, tiny.height), (1.0, 1.0));
        assert_eq!(
            content_area_inside_frame(content_area, FrameInsets::default()),
            content_area
        );
    }

    #[test]
    fn the_preview_conforms_to_the_output_aspect_as_electron_does() {
        let landscape = 1920.0 / 1080.0;
        let portrait = 1080.0 / 1920.0;
        // The default 960x540 video at 16:9: already conformed.
        assert_eq!(
            conform_content_to_aspect((960.0, 540.0), landscape, 0.0, 900.0),
            None
        );
        // A vertical preset: the width would need a 1707 pt tall video, more
        // than the work area leaves, so the height takes the room and the
        // width follows it (a portrait window).
        assert_eq!(
            conform_content_to_aspect((960.0, 540.0), portrait, 0.0, 900.0),
            Some((506.0, 900.0))
        );
        // Back to landscape: the narrow width stays, the height follows.
        assert_eq!(
            conform_content_to_aspect((506.0, 900.0), landscape, 0.0, 900.0),
            Some((506.0, 285.0))
        );
        // Electron's in-content bar counts in the height and not the video.
        assert_eq!(
            conform_content_to_aspect((960.0, 540.0), landscape, 28.0, 900.0),
            Some((960.0, 568.0))
        );
        // A tall enough display keeps the width.
        assert_eq!(
            conform_content_to_aspect((400.0, 225.0), portrait, 0.0, 2000.0),
            Some((400.0, 711.0))
        );
        // No ratio: nothing to conform to.
        assert_eq!(
            conform_content_to_aspect((960.0, 540.0), 0.0, 0.0, 900.0),
            None
        );
    }

    #[test]
    fn the_preview_min_size_follows_the_output_aspect() {
        assert_eq!(preview_min_content_size(16.0 / 9.0, 28.0), (320.0, 208.0));
        assert_eq!(preview_min_content_size(9.0 / 16.0, 0.0), (320.0, 569.0));
        assert_eq!(preview_min_content_size(f64::NAN, 0.0), (320.0, 180.0));
    }

    #[test]
    fn the_aspect_lock_minimum_stays_above_the_window_minimum() {
        // Windows' Preview window is never under 320x208: at 16:9 the lock's
        // least content is as tall as that, wider than 320.
        assert_eq!(
            aspect_min_content(16.0 / 9.0, (320.0, 208.0)),
            (370.0, 208.0)
        );
        // Portrait: the 320 width already gives more than 208 of height.
        assert_eq!(
            aspect_min_content(9.0 / 16.0, (320.0, 208.0)),
            (320.0, 569.0)
        );
        // No ratio: 16:9.
        assert_eq!(aspect_min_content(0.0, (320.0, 180.0)), (320.0, 180.0));
    }

    /// Gap L3: Windows' drag-resize keeps the floating Preview's content at
    /// the output's aspect, as Electron's `setAspectRatio` does.
    #[test]
    fn a_drag_resize_keeps_the_content_at_the_output_aspect() {
        let landscape = 16.0 / 9.0;
        let portrait = 9.0 / 16.0;
        // A 16 px wide frame and a 39 px tall one (borders and title bar).
        let chrome = (16, 39);
        let min = (320, 180);
        let at = |left, top, width, height| Edges {
            left,
            top,
            right: left + width + chrome.0,
            bottom: top + height + chrome.1,
        };
        // The right edge pulled from 960 to 1280: the height follows down.
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::Right,
                at(100, 50, 1280, 540),
                chrome,
                landscape,
                min
            ),
            at(100, 50, 1280, 720)
        );
        // The left edge: the right edge stays put.
        let left = aspect_sizing_edges(
            SizingEdge::Left,
            at(0, 50, 1280, 540),
            chrome,
            landscape,
            min,
        );
        assert_eq!(left, at(0, 50, 1280, 720));
        assert_eq!(left.right, at(0, 50, 1280, 540).right);
        // The bottom edge pulled down: the width follows to the right.
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::Bottom,
                at(100, 50, 960, 720),
                chrome,
                landscape,
                min
            ),
            at(100, 50, 1280, 720)
        );
        // The top edge: the bottom stays put.
        let top = aspect_sizing_edges(
            SizingEdge::Top,
            at(100, 0, 960, 720),
            chrome,
            landscape,
            min,
        );
        assert_eq!(top.bottom, at(100, 0, 960, 720).bottom);
        assert_eq!(
            (
                top.right - top.left - chrome.0,
                top.bottom - top.top - chrome.1
            ),
            (1280, 720)
        );
        // A corner follows the dimension pulled further: straight down from
        // the bottom-right grows the window, never leaves it as it was.
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::BottomRight,
                at(100, 50, 960, 900),
                chrome,
                landscape,
                min
            ),
            at(100, 50, 1600, 900)
        );
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::BottomRight,
                at(100, 50, 1600, 540),
                chrome,
                landscape,
                min
            ),
            at(100, 50, 1600, 900)
        );
        // The top-left corner keeps the bottom-right corner.
        let top_left = aspect_sizing_edges(
            SizingEdge::TopLeft,
            at(0, 0, 1600, 540),
            chrome,
            landscape,
            min,
        );
        let proposed = at(0, 0, 1600, 540);
        assert_eq!(
            (top_left.right, top_left.bottom),
            (proposed.right, proposed.bottom)
        );
        assert_eq!(top_left.bottom - top_left.top - chrome.1, 900);
        // A vertical preset: a portrait window.
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::Bottom,
                at(0, 0, 400, 960),
                chrome,
                portrait,
                (320, 569)
            ),
            at(0, 0, 540, 960)
        );
        // Never smaller than the least size, at the aspect.
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::Right,
                at(0, 0, 100, 540),
                chrome,
                landscape,
                min
            ),
            at(0, 0, 320, 180)
        );
        assert_eq!(
            aspect_sizing_edges(
                SizingEdge::Bottom,
                at(0, 0, 400, 300),
                chrome,
                portrait,
                (320, 569)
            ),
            at(0, 0, 320, 569)
        );
        // No ratio: the drag stands.
        let free = at(0, 0, 700, 300);
        assert_eq!(
            aspect_sizing_edges(SizingEdge::Right, free, chrome, 0.0, min),
            free
        );
        assert_eq!(
            aspect_sizing_edges(SizingEdge::Right, free, chrome, f64::NAN, min),
            free
        );
    }

    /// Gap L3, the review's case: a 1920x1080 display at 100 % with a 48 px
    /// taskbar, the Preview's 640x360 content at y=300, then a 9:16 preset.
    /// The window takes the work area's height and moves up so its bottom
    /// edge stays on the screen, never under the taskbar.
    #[test]
    fn a_portrait_preset_keeps_a_low_preview_window_on_the_screen() {
        let work = Edges {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        // Windows 11's frame at 100 %: 8 px borders (mostly invisible) and
        // a 31 px title bar.
        let chrome = FrameChrome {
            left: 8,
            top: 31,
            right: 8,
            bottom: 8,
        };
        let outer = Edges {
            left: 100 - 8,
            top: 300 - 31,
            right: 100 + 640 + 8,
            bottom: 300 + 360 + 8,
        };
        let room = f64::from(work.bottom - work.top - chrome.height());
        let content = conform_content_to_aspect((640.0, 360.0), 9.0 / 16.0, 0.0, room)
            .expect("a portrait preset resizes");
        assert_eq!(content, (559.0, 993.0));
        let placed =
            place_content_in_work_area(outer, chrome, (content.0 as i32, content.1 as i32), work);
        assert_eq!(
            placed,
            Edges {
                left: 92,
                top: 0,
                right: 92 + 559 + 16,
                bottom: 1032,
            }
        );
        // Back to 16:9 at the top: the top-left stays where it is.
        let landscape = conform_content_to_aspect((559.0, 993.0), 16.0 / 9.0, 0.0, room).unwrap();
        let back = place_content_in_work_area(
            placed,
            chrome,
            (landscape.0 as i32, landscape.1 as i32),
            work,
        );
        assert_eq!((back.left, back.top), (92, 0));
        // A window near the right edge moves left to stay on the screen.
        let right = place_content_in_work_area(
            Edges {
                left: 1700,
                top: 100,
                right: 2000,
                bottom: 400,
            },
            chrome,
            (640, 360),
            work,
        );
        assert_eq!((right.right, right.left), (1920, 1920 - 656));
        // Content larger than the work area is clamped to it.
        let huge = place_content_in_work_area(outer, chrome, (4000, 4000), work);
        assert_eq!(huge, work);
    }

    /// Gap L3, the review's small screen: 1366x768 at 125 % with a 48 pt
    /// taskbar leaves 566 pt of work area; less the frame, 527 pt of
    /// content. A 9:16 lock's 569 pt minimum is clamped to that, so the
    /// whole window fits.
    #[test]
    fn a_portrait_minimum_fits_a_small_screen_at_125_percent() {
        let scale = 1.25;
        let work = Edges {
            left: 0,
            top: 0,
            right: 1366,
            bottom: 768 - 60,
        };
        let chrome = FrameChrome {
            left: 10,
            top: 39,
            right: 10,
            bottom: 10,
        };
        let room = f64::from(work.bottom - work.top - chrome.height()) / scale;
        assert_eq!(room, 527.2);
        let ratio = 9.0 / 16.0;
        let min = aspect_min_content(ratio, (320.0, 208.0));
        assert_eq!(min, (320.0, 569.0));
        let fitted = fit_min_content_to_room(min, ratio, room);
        assert_eq!(fitted, (296.0, 527.0));
        // The conformed window fits the work area whole.
        let content = conform_content_to_aspect((512.0, 288.0), ratio, 0.0, room).unwrap();
        let device = (
            (content.0 * scale).round() as i32,
            (content.1 * scale).round() as i32,
        );
        let placed = place_content_in_work_area(
            Edges {
                left: 200,
                top: 300,
                right: 200 + 640 + 20,
                bottom: 300 + 360 + 49,
            },
            chrome,
            device,
            work,
        );
        assert!(
            placed.top >= work.top && placed.bottom <= work.bottom,
            "{placed:?}"
        );
        assert_eq!(placed.bottom - placed.top - chrome.height(), device.1);
        // A minimum that fits, or an unknown room, stands.
        assert_eq!(fit_min_content_to_room(min, ratio, 900.0), min);
        assert_eq!(fit_min_content_to_room(min, ratio, 0.0), min);
    }

    #[test]
    fn the_sizing_edge_reads_windows_wmsz_values() {
        assert_eq!(SizingEdge::from_wmsz(1), Some(SizingEdge::Left));
        assert_eq!(SizingEdge::from_wmsz(2), Some(SizingEdge::Right));
        assert_eq!(SizingEdge::from_wmsz(3), Some(SizingEdge::Top));
        assert_eq!(SizingEdge::from_wmsz(4), Some(SizingEdge::TopLeft));
        assert_eq!(SizingEdge::from_wmsz(5), Some(SizingEdge::TopRight));
        assert_eq!(SizingEdge::from_wmsz(6), Some(SizingEdge::Bottom));
        assert_eq!(SizingEdge::from_wmsz(7), Some(SizingEdge::BottomLeft));
        assert_eq!(SizingEdge::from_wmsz(8), Some(SizingEdge::BottomRight));
        assert_eq!(SizingEdge::from_wmsz(0), None);
        assert_eq!(SizingEdge::from_wmsz(9), None);
    }

    #[test]
    fn a_frame_comes_back_inside_the_display_it_overlaps_most() {
        // A 1512x982 built-in display with a 37 pt menu bar, and a 1920x1080
        // display to its right, a little higher.
        let displays = [
            display(0.0, 0.0, 1512.0, 982.0, 37.0),
            display(1512.0, -100.0, 1920.0, 1080.0, 25.0),
        ];
        // Inside: unchanged.
        let inside = Rect::new(100.0, 140.0, 1000.0, 700.0);
        assert_eq!(clamp_frame_to_work_area(inside, &displays), inside);
        // Under the menu bar: pushed down into the work area.
        assert_eq!(
            clamp_frame_to_work_area(Rect::new(100.0, 0.0, 1000.0, 700.0), &displays),
            Rect::new(100.0, 37.0, 1000.0, 700.0)
        );
        // Mostly on the second display: clamped into that one.
        assert_eq!(
            clamp_frame_to_work_area(Rect::new(3300.0, 500.0, 600.0, 400.0), &displays),
            Rect::new(2832.0, 500.0, 600.0, 400.0)
        );
        // A display that was unplugged: the nearest one, and no larger than
        // its work area.
        assert_eq!(
            clamp_frame_to_work_area(Rect::new(-5000.0, 200.0, 2000.0, 1200.0), &displays),
            Rect::new(0.0, 37.0, 1512.0, 945.0)
        );
        // No display known: kept.
        assert_eq!(clamp_frame_to_work_area(inside, &[]), inside);
    }

    #[test]
    fn frames_read_and_write_as_electrons_rectangle() {
        let rect = Rect::from_json(&json!({"x": 10.4, "y": -20, "width": 640, "height": 400}))
            .expect("a frame");
        assert_eq!(rect, Rect::new(10.4, -20.0, 640.0, 400.0));
        assert_eq!(
            rect.to_json(),
            json!({"x": 10, "y": -20, "width": 640, "height": 400})
        );
        for bad in [
            json!(null),
            json!({"x": 1, "y": 2, "width": 0, "height": 5}),
            json!({"x": 1, "y": 2, "width": 3}),
            json!({"x": "1", "y": 2, "width": 3, "height": 4}),
        ] {
            assert_eq!(Rect::from_json(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_prefs_file_merges_like_electron_and_survives_a_bad_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = WindowPrefsFile::new(dir.path(), PREVIEW_WINDOW_PREFS_FILE, true);
        // Missing: empty, a new install.
        assert!(file.load().is_empty());
        assert!(!PreviewWindowPrefs::from_json(&file.load()).existing_install);
        let patch = |value: Value| match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        file.save(patch(json!({"open": true}))).expect("save");
        file.save(patch(json!({"mode": "floating", "alwaysOnTop": true})))
            .expect("save");
        file.save(close_prefs(
            Some(Rect::new(700.0, 300.0, 640.0, 400.0)),
            true,
        ))
        .expect("save");
        // An Electron key this app does not read is kept.
        let mut electron = file.load();
        electron.insert("someElectronKey".into(), json!(7));
        std::fs::write(file.path(), Value::Object(electron).to_string()).expect("write");
        file.save(patch(json!({"alwaysOnTop": false})))
            .expect("save");
        let saved = file.load();
        assert_eq!(saved.get("someElectronKey"), Some(&json!(7)));
        let prefs = PreviewWindowPrefs::from_json(&saved);
        assert_eq!(
            prefs,
            PreviewWindowPrefs {
                frame: Some(Rect::new(700.0, 300.0, 640.0, 400.0)),
                always_on_top: false,
                open: Some(true),
                mode: Some("floating".into()),
                existing_install: true,
            }
        );
        assert!(prefs.restore_on_launch());
        // A user's close says closed; quitting kept it open (above).
        file.save(close_prefs(None, false)).expect("save");
        assert!(!PreviewWindowPrefs::from_json(&file.load()).restore_on_launch());
        // A corrupt file reads as empty and the next save replaces it.
        std::fs::write(file.path(), "{not json").expect("write");
        assert!(file.load().is_empty());
        file.save(patch(json!({"mode": "docked"}))).expect("save");
        assert_eq!(file.load().get("mode"), Some(&json!("docked")));
        // A disabled file (a smoke run) neither reads nor writes.
        let off = WindowPrefsFile::new(dir.path(), PREVIEW_WINDOW_PREFS_FILE, false);
        assert!(off.load().is_empty());
        off.save(patch(json!({"mode": "floating"}))).expect("save");
        assert_eq!(file.load().get("mode"), Some(&json!("docked")));
        // `alwaysOnTop` counts only when exactly true.
        let forged = patch(json!({"alwaysOnTop": "true"}));
        assert!(!PreviewWindowPrefs::from_json(&forged).always_on_top);
    }

    #[test]
    fn electrons_mode_less_preview_state_reads_as_docked_once() {
        let object = |value: Value| match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        let patch = |value: Value| electron_preview_crossover_patch(&object(value));
        // What a new Electron install leaves while its Preview is docked.
        assert_eq!(
            patch(json!({"open": true})),
            Some(object(json!({"gpuiAdopted": true, "mode": "docked"})))
        );
        // Closed in Electron, or with a frame: still no mode, still docked.
        assert_eq!(
            patch(json!({"open": false, "frame": {"x": 1, "y": 2, "width": 640, "height": 360}})),
            Some(object(json!({"gpuiAdopted": true, "mode": "docked"})))
        );
        // A mode Electron never writes reads as no mode.
        assert_eq!(
            patch(json!({"open": true, "mode": "attached"})),
            Some(object(json!({"gpuiAdopted": true, "mode": "docked"})))
        );
        // A mode the streamer chose in Electron stays; only the mark is added.
        for mode in ["floating", "docked"] {
            assert_eq!(
                patch(json!({"open": true, "mode": mode})),
                Some(object(json!({"gpuiAdopted": true})))
            );
        }
        // A new install, and every state this app wrote: never touched.
        assert_eq!(patch(json!({})), None);
        assert_eq!(patch(json!({"open": false, "gpuiAdopted": true})), None);
        assert_eq!(
            patch(json!({"open": true, "mode": "docked", "gpuiAdopted": true})),
            None
        );
        assert_eq!(
            patch(json!({"open": true, "mode": "floating", "gpuiAdopted": true})),
            None
        );
    }

    #[test]
    fn crossover_adoption_runs_once_and_keeps_floating_chosen_afterward() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = WindowPrefsFile::new(dir.path(), PREVIEW_WINDOW_PREFS_FILE, true);
        let object = |value: Value| match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        };

        // Electron profile where the streamer never popped Preview out, with a
        // saved frame and Keep on top flag intact.
        file.save(object(json!({
            "open": true,
            "alwaysOnTop": true,
            "frame": {"x": 120, "y": 80, "width": 800, "height": 478}
        })))
        .expect("seed electron prefs");

        // First launch: docks once and marks gpuiAdopted, keeping other keys.
        let first_patch = electron_preview_crossover_patch(&file.load())
            .expect("first launch adopts mode-less Electron prefs");
        file.save(first_patch).expect("apply adoption patch");
        let adopted = file.load();
        assert_eq!(adopted.get("mode"), Some(&json!("docked")));
        assert_eq!(adopted.get(PREVIEW_GPUI_MARK_KEY), Some(&json!(true)));
        assert_eq!(adopted.get("alwaysOnTop"), Some(&json!(true)));
        assert_eq!(
            PreviewWindowPrefs::from_json(&adopted).frame,
            Some(Rect::new(120.0, 80.0, 800.0, 478.0))
        );

        // Second launch: already adopted, never touched again.
        assert_eq!(electron_preview_crossover_patch(&file.load()), None);

        // Streamer pops Preview out after adoption; subsequent launch keeps floating.
        file.save(object(json!({
            "open": true,
            "mode": "floating",
            "gpuiAdopted": true
        })))
        .expect("save floating choice");
        assert_eq!(electron_preview_crossover_patch(&file.load()), None);
        let prefs = PreviewWindowPrefs::from_json(&file.load());
        assert_eq!(prefs.mode.as_deref(), Some("floating"));
        assert!(prefs.restore_on_launch());
        assert_eq!(prefs.frame, Some(Rect::new(120.0, 80.0, 800.0, 478.0)));
    }

    #[test]
    fn persistence_follows_electrons_smoke_switches() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert!(persistence_enabled(env(&[])));
        assert!(!persistence_enabled(env(&[(
            "VIDEORC_DISABLE_AUTO_PREVIEW",
            "1"
        )])));
        assert!(persistence_enabled(env(&[(
            "VIDEORC_DISABLE_AUTO_PREVIEW",
            "0"
        )])));
        assert!(!persistence_enabled(env(&[(
            "VIDEORC_SMOKE_OUTPUT_DIR",
            "/tmp/out"
        )])));
        assert!(persistence_enabled(env(&[(
            "VIDEORC_SMOKE_OUTPUT_DIR",
            ""
        )])));
    }

    #[test]
    fn initial_and_restored_frames_clamp_to_work_area_at_high_scale_while_keeping_min_size() {
        // 3440x1440 at 225% scale: 1528.89 x 640 logical px, minus 40 px taskbar = 600 px tall.
        let high_scale_work = Rect::new(0.0, 0.0, 1528.0, 600.0);
        let main_desired = (1180.0, 780.0);
        let main_min = (960.0, 660.0);

        let initial = centered_frame_in_work_area(main_desired, main_min, high_scale_work);
        assert_eq!(initial.width, 1180.0);
        assert_eq!(initial.height, 600.0);
        assert!(initial.y >= high_scale_work.y);
        assert!(initial.bottom() <= high_scale_work.bottom());
        assert_eq!(
            clamp_min_size_to_work_area(main_min, high_scale_work),
            (960.0, 600.0)
        );

        // Normal 100% display keeps the full desired size and minimum size.
        let normal_work = Rect::new(0.0, 0.0, 1920.0, 1040.0);
        let normal_initial = centered_frame_in_work_area(main_desired, main_min, normal_work);
        assert_eq!(normal_initial.width, 1180.0);
        assert_eq!(normal_initial.height, 780.0);
        assert_eq!(
            clamp_min_size_to_work_area(main_min, normal_work),
            (960.0, 660.0)
        );

        // Restored frame saved taller than the 225% work area clamps to work area,
        // and a restored frame smaller than min_size expands up to min_size when it fits.
        let high_display = [Display {
            bounds: Rect::new(0.0, 0.0, 1528.0, 640.0),
            work_area: high_scale_work,
        }];
        let restored_tall = clamp_restored_frame_to_work_area(
            Rect::new(100.0, 20.0, 1180.0, 780.0),
            main_min,
            &high_display,
        );
        assert_eq!(restored_tall.height, 600.0);
        assert_eq!(restored_tall.y, 0.0);
        assert_eq!(
            min_size_for_frame(restored_tall, main_min, &high_display),
            (960.0, 600.0)
        );

        let normal_display = [Display {
            bounds: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            work_area: normal_work,
        }];
        let restored_small = clamp_restored_frame_to_work_area(
            Rect::new(50.0, 50.0, 400.0, 300.0),
            main_min,
            &normal_display,
        );
        assert_eq!(restored_small.width, 960.0);
        assert_eq!(restored_small.height, 660.0);
    }
}

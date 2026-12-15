//! The ring light's X11 side (plan 263, "X11"), on the app's own x11rb
//! connection, beside GPUI's:
//!
//! - **Monitors** from RandR (`RRGetMonitors`): GPUI's X11 displays are X
//!   screens, not monitors, and X11 never reports display changes to GPUI.
//!   A monitor's identity is its RandR name.
//! - **Placement and stacking**: GPUI creates X11 windows 2 px to the right,
//!   and window managers ignore `_NET_WM_STATE_ABOVE` on override-redirect
//!   windows, so the light is moved to the monitor's exact rectangle and
//!   raised with `ConfigureWindow` (again every 2 s and on every RandR
//!   event).
//! - **Click-through**: an empty XShape input region.
//! - **The compositor**: an owner of `_NET_WM_CM_S<screen>` blends ARGB
//!   windows; without one the light is four solid strips.
//! - **Changes**: a thread on a second connection waits for RandR's screen,
//!   CRTC and output notifications.

use serde_json::{Value, json};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ClipOrdering, ConfigureWindowAux, ConnectionExt as _, MapState, StackMode, Window,
};
use x11rb::rust_connection::RustConnection;

/// A monitor as RandR reports it, in device pixels on the X screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    pub name: String,
    pub primary: bool,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A rectangle in device pixels on the X screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn json(self) -> Value {
        json!({ "x": self.x, "y": self.y, "width": self.width, "height": self.height })
    }
}

pub struct X11 {
    conn: RustConnection,
    screen: usize,
    root: Window,
    /// `_NET_WM_CM_S<screen>`.
    cm_selection: u32,
    randr: bool,
    shape: bool,
}

fn error(what: &str, error: impl std::fmt::Display) -> String {
    format!("{what}: {error}")
}

impl X11 {
    pub fn connect() -> Result<Self, String> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| error("the X connection", e))?;
        let root = conn
            .setup()
            .roots
            .get(screen)
            .map(|screen| screen.root)
            .ok_or("the X server has no such screen")?;
        let cm_name = format!("_NET_WM_CM_S{screen}");
        let cm_selection = conn
            .intern_atom(false, cm_name.as_bytes())
            .map_err(|e| error("intern_atom", e))?
            .reply()
            .map_err(|e| error("intern_atom reply", e))?
            .atom;
        let has = |name: &'static str| conn.extension_information(name).ok().flatten().is_some();
        let randr = has(randr::X11_EXTENSION_NAME)
            && conn
                .randr_query_version(1, 5)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|version| (version.major_version, version.minor_version) >= (1, 5));
        let shape = has(shape::X11_EXTENSION_NAME);
        Ok(Self {
            conn,
            screen,
            root,
            cm_selection,
            randr,
            shape,
        })
    }

    /// Why the light can't be drawn on this X server, if it can't: the
    /// input region needs XShape.
    pub fn unavailable_reason(&self) -> Option<&'static str> {
        (!self.shape).then_some("Your X server can't let clicks pass through a window (no XShape).")
    }

    /// The active monitors; with no RandR 1.5, the whole X screen as one.
    pub fn monitors(&self) -> Result<Vec<Monitor>, String> {
        if !self.randr {
            let screen = &self.conn.setup().roots[self.screen];
            return Ok(vec![Monitor {
                name: format!("screen-{}", self.screen),
                primary: true,
                x: 0,
                y: 0,
                width: u32::from(screen.width_in_pixels),
                height: u32::from(screen.height_in_pixels),
            }]);
        }
        let reply = self
            .conn
            .randr_get_monitors(self.root, true)
            .map_err(|e| error("RRGetMonitors", e))?
            .reply()
            .map_err(|e| error("RRGetMonitors reply", e))?;
        let mut monitors = Vec::with_capacity(reply.monitors.len());
        for monitor in reply.monitors {
            let name = self
                .conn
                .get_atom_name(monitor.name)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| String::from_utf8_lossy(&reply.name).into_owned())
                .unwrap_or_else(|| format!("monitor-{}", monitor.name));
            monitors.push(Monitor {
                name,
                primary: monitor.primary,
                x: i32::from(monitor.x),
                y: i32::from(monitor.y),
                width: u32::from(monitor.width),
                height: u32::from(monitor.height),
            });
        }
        Ok(monitors)
    }

    /// Whether a compositor owns `_NET_WM_CM_S<screen>` (so ARGB windows are
    /// blended).
    pub fn compositor(&self) -> bool {
        self.conn
            .get_selection_owner(self.cm_selection)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.owner != x11rb::NONE)
    }

    /// Puts `window` on `rect` exactly and raises it, and gives it an empty
    /// input region (every click goes through).
    pub fn place(&self, window: Window, rect: PixelRect) -> Result<(), String> {
        self.conn
            .configure_window(
                window,
                &ConfigureWindowAux::new()
                    .x(rect.x)
                    .y(rect.y)
                    .width(rect.width.max(1))
                    .height(rect.height.max(1))
                    .stack_mode(StackMode::ABOVE),
            )
            .map_err(|e| error("configure_window(place)", e))?;
        self.clear_input(window)?;
        self.conn.flush().map_err(|e| error("flush(place)", e))
    }

    fn clear_input(&self, window: Window) -> Result<(), String> {
        if !self.shape {
            return Err("no XShape on this X server".into());
        }
        self.conn
            .shape_rectangles(
                shape::SO::SET,
                shape::SK::INPUT,
                ClipOrdering::UNSORTED,
                window,
                0,
                0,
                &[],
            )
            .map_err(|e| error("shape_rectangles(input)", e))?;
        Ok(())
    }

    /// Raises the windows above every other (override-redirect windows are
    /// stacked by the client, not the window manager).
    pub fn raise(&self, windows: &[Window]) {
        for window in windows {
            let _ = self.conn.configure_window(
                *window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            );
        }
        let _ = self.conn.flush();
    }

    /// What the X server says about `window`, for `ring-light-state`.
    pub fn read_back(&self, window: Window) -> Value {
        let geometry = self
            .conn
            .get_geometry(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let attributes = self
            .conn
            .get_window_attributes(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let input = if self.shape {
            self.conn
                .shape_get_rectangles(window, shape::SK::INPUT)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| {
                    reply
                        .rectangles
                        .iter()
                        .map(|rect| json!([rect.x, rect.y, rect.width, rect.height]))
                        .collect::<Vec<_>>()
                })
        } else {
            None
        };
        let stack = self.stack_position(window);
        json!({
            "window": window,
            "geometry": geometry.as_ref().map(|g| json!({
                "x": g.x, "y": g.y, "width": g.width, "height": g.height,
                "depth": g.depth, "root": g.root,
            })),
            "overrideRedirect": attributes.as_ref().map(|a| a.override_redirect),
            "mapped": attributes.as_ref().map(|a| a.map_state == MapState::VIEWABLE),
            "inputRectangles": input,
            "inputEmpty": input.as_ref().map(Vec::is_empty),
            "stack": stack,
        })
    }

    /// The window's place among the root's children (bottom to top), and
    /// whether any viewable window is above it.
    fn stack_position(&self, window: Window) -> Value {
        let Some(tree) = self
            .conn
            .query_tree(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            return Value::Null;
        };
        let Some(index) = tree.children.iter().position(|child| *child == window) else {
            return json!({ "index": null, "count": tree.children.len() });
        };
        let above: Vec<Window> = tree.children[index + 1..]
            .iter()
            .copied()
            .filter(|child| {
                self.conn
                    .get_window_attributes(*child)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|a| a.map_state == MapState::VIEWABLE)
            })
            .collect();
        json!({
            "index": index,
            "count": tree.children.len(),
            "viewableAbove": above,
        })
    }

    /// The root window's children, bottom to top (the smoke's stacking
    /// check against a test window).
    pub fn children(&self) -> Vec<Window> {
        self.conn
            .query_tree(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|tree| tree.children)
            .unwrap_or_default()
    }

    pub fn randr(&self) -> bool {
        self.randr
    }

    /// Calls `changed` from a thread of its own on every RandR screen, CRTC
    /// or output change, for the app's life. Its own connection: the
    /// app's stays free for the main thread.
    pub fn watch(changed: impl Fn() + Send + 'static) -> Result<(), String> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| error("the X connection", e))?;
        let root = conn.setup().roots[screen].root;
        conn.randr_query_version(1, 5)
            .map_err(|e| error("RRQueryVersion", e))?
            .reply()
            .map_err(|e| error("RRQueryVersion reply", e))?;
        conn.randr_select_input(
            root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::CRTC_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE,
        )
        .map_err(|e| error("RRSelectInput", e))?;
        conn.flush().map_err(|e| error("flush(RRSelectInput)", e))?;
        std::thread::Builder::new()
            .name("ring-light-randr".into())
            .spawn(move || {
                while let Ok(event) = conn.wait_for_event() {
                    use x11rb::protocol::Event;
                    if matches!(
                        event,
                        Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_)
                    ) {
                        // A burst (a mode change sends several) is read
                        // once on the other side.
                        changed();
                    }
                }
            })
            .map_err(|e| error("the RandR thread", e))?;
        Ok(())
    }
}

/// The X11 id of a GPUI window, from its raw handle.
pub fn window_id(window: &gpui::Window) -> Option<Window> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

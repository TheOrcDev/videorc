//! The ring light on Linux (plan 263 R6): GPUI windows, since GPUI already
//! speaks layer shell.
//!
//! - **Wayland** (wlroots, KDE): one `WindowKind::LayerShell` window on the
//!   chosen output, layer `Overlay`, all four anchors, keyboard `None`,
//!   exclusive zone -1 (0 would move it clear of Waybar's or a KDE panel's
//!   zone, off the screen edge), and an empty input region set in
//!   `build_root_view`, before GPUI's first buffer. GPUI sends the window's
//!   bounds as the layer size, so an output that changes size gets a new
//!   window. Without `zwlr_layer_shell_v1` (GNOME) the light is
//!   unavailable, with the reason.
//! - **X11**: override-redirect `PopUp` windows placed, raised and given an
//!   empty input shape from the app's own connection ([`x11`]): one ARGB
//!   window over the monitor with a compositor, four solid strips without.
//!
//! The presenter's calls come from the controller with no GPUI context, so
//! it records what it wants and does the window work in a foreground task
//! straight after (the [`Presenter`] trait stays as macOS has it). The
//! screens are read from RandR on X11 and from GPUI's displays on Wayland,
//! where the display observer refreshes them before it tells the
//! controller.

// The controller's module allows dead code until R3 to R5 land; this one
// keeps the lint.
#![warn(dead_code)]

mod view;
mod wayland;
mod x11;

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gpui::layer_shell::{
    Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
};
use gpui::{
    App, AppContext, AsyncApp, Bounds, Pixels, Subscription, Task, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size,
};
use serde_json::{Value, json};
use uuid::Uuid;
use videorc_app_core::ring_light::{DisplayId, Edges, Look, ScreenInfo, strips};

use super::Presenter;
use view::{LightView, Part, SharedReport};
use x11::PixelRect;

/// The layer surface's namespace (compositors match rules on it).
pub const NAMESPACE: &str = "videorc-ring-light";

/// How often the X11 light is raised again (the Windows capture outline's
/// cadence): override-redirect windows are stacked by the client.
const RESTACK_EVERY: Duration = Duration::from_secs(2);

/// GNOME's Mutter and any compositor without `zwlr_layer_shell_v1`.
pub const NO_LAYER_SHELL: &str = "Your desktop doesn't let apps draw over other windows.";

/// Debug smokes: the compositor is taken to have no layer shell (GNOME has
/// none; the lab has only Sway). Honoured only in a debug build's smoke run.
pub const NO_LAYER_SHELL_ENV: &str = "VIDEORC_RING_LIGHT_NO_LAYER_SHELL";

/// Neither Wayland nor X11.
const NO_DISPLAY_SERVER: &str = "The ring light needs a Wayland or X11 desktop.";

/// The Linux line under Screen: the portal ScreenCast API has no window
/// exclusion, so the light shows in any capture of its screen.
pub const CAPTURE_NOTE: &str = "On Linux the ring light shows in a capture of this screen.";

/// One screen, as this presenter reads it.
#[derive(Debug, Clone)]
struct LinuxScreen {
    info: ScreenInfo,
    /// The output's connector ("DP-1", "HEADLESS-1", "XWAYLAND0").
    connector: String,
    /// Wayland: GPUI's display (its `wl_output`) and its logical bounds.
    gpui: Option<(gpui::DisplayId, Bounds<Pixels>)>,
    /// X11: the RandR monitor, in device pixels.
    pixels: Option<PixelRect>,
}

enum Server {
    Wayland { probe: wayland::Probe },
    X11 { x: Box<x11::X11> },
    Missing { reason: String },
}

impl Server {
    fn id(&self) -> &'static str {
        match self {
            Server::Wayland { .. } => "wayland",
            Server::X11 { .. } => "x11",
            Server::Missing { .. } => "none",
        }
    }
}

#[derive(Debug, Clone)]
struct Want {
    display: DisplayId,
    look: Look,
    lit: bool,
}

/// What the light's windows were opened for: a change here opens them
/// again; anything else (warmth, brightness, a lit change) goes to the open
/// views.
#[derive(Debug, Clone, PartialEq)]
struct Frame {
    display: DisplayId,
    /// Wayland: the output's logical bounds (the layer size).
    bounds: Option<Bounds<Pixels>>,
    gpui_display: Option<gpui::DisplayId>,
    /// X11: the monitor's rectangle.
    pixels: Option<PixelRect>,
    /// X11: blended (one window) or not (strips).
    compositor: bool,
    /// The strips' shape (X11 without a compositor): their windows are the
    /// band, so the width and the edges place them.
    strips: Option<(u32, Edges)>,
}

struct LightWindow {
    part: Part,
    handle: WindowHandle<LightView>,
    report: SharedReport,
    /// X11: the window's id and where it was put.
    x11: Option<(u32, PixelRect)>,
}

struct Shown {
    frame: Frame,
    windows: Vec<LightWindow>,
    /// Wayland: the options handed to GPUI (layer shell has no getters).
    layer: Option<LayerShellOptions>,
}

struct Shared {
    cx: AsyncApp,
    server: Server,
    screens: Vec<LinuxScreen>,
    want: Option<Want>,
    fading: bool,
    shown: Option<Shown>,
    scheduled: bool,
    last_error: Option<String>,
    /// Light windows opened in this run (a reopen on resize shows here).
    opens: u32,
    restack: Option<Task<()>>,
    /// Tests: GPUI's test platform opens every window, so a failed open is
    /// made here; every attempt is counted.
    #[cfg(test)]
    refuse_opens: Option<String>,
    #[cfg(test)]
    open_attempts: u32,
}

pub struct LinuxPresenter {
    shared: Rc<RefCell<Shared>>,
    _displays: Option<Subscription>,
}

/// The X11 scale GPUI draws at, as far as the app knows it before a window
/// exists: `platform::linux::x11_scale` hands GPUI `GPUI_X11_SCALE_FACTOR`
/// unless the server has `Xft.dpi`. Only the screens' sizes in points use
/// it; the light is placed in device pixels.
fn x11_scale_guess() -> f64 {
    std::env::var("GPUI_X11_SCALE_FACTOR")
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|scale| scale.is_normal() && *scale > 0.0)
        .unwrap_or(1.0)
}

fn display_id_of(connector: &str) -> DisplayId {
    DisplayId::new(Uuid::new_v5(&Uuid::NAMESPACE_DNS, connector.as_bytes()).to_string())
}

/// X11 monitors as screens. Their identity is the v5 UUID of the RandR
/// name, the same as GPUI's on Wayland for the same connector, so a pick
/// survives a switch between an X11 and a Wayland session.
fn x11_screens(monitors: &[x11::Monitor]) -> Vec<LinuxScreen> {
    let scale = x11_scale_guess();
    let any_primary = monitors.iter().any(|monitor| monitor.primary);
    monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| LinuxScreen {
            info: ScreenInfo {
                id: display_id_of(&monitor.name),
                name: monitor.name.clone(),
                builtin: wayland::builtin_connector(&monitor.name),
                main: if any_primary {
                    monitor.primary
                } else {
                    index == 0
                },
                size: (
                    f64::from(monitor.width) / scale,
                    f64::from(monitor.height) / scale,
                ),
                scale,
                headroom: 1.0,
            },
            connector: monitor.name.clone(),
            gpui: None,
            pixels: Some(PixelRect {
                x: monitor.x,
                y: monitor.y,
                width: monitor.width,
                height: monitor.height,
            }),
        })
        .collect()
}

/// GPUI's Wayland displays, named from the probe.
fn wayland_screens(probe: &wayland::Probe, cx: &App) -> Vec<LinuxScreen> {
    let primary = cx.primary_display().map(|display| display.id());
    cx.displays()
        .iter()
        .enumerate()
        .map(|(index, display)| {
            let uuid = display.uuid().ok();
            let output = uuid.as_ref().and_then(|uuid| probe.output_for(uuid));
            let fallback = format!("Display {}", index + 1);
            let connector = output
                .and_then(|output| output.name.clone())
                .unwrap_or_else(|| fallback.clone());
            let bounds = display.bounds();
            LinuxScreen {
                info: ScreenInfo {
                    id: DisplayId::new(match uuid {
                        Some(uuid) => uuid.to_string(),
                        None => format!("wayland-{}", u64::from(display.id())),
                    }),
                    name: wayland::screen_name(output, &fallback),
                    builtin: wayland::builtin_connector(&connector),
                    main: primary.map_or(index == 0, |primary| primary == display.id()),
                    size: (
                        f64::from(f32::from(bounds.size.width)),
                        f64::from(f32::from(bounds.size.height)),
                    ),
                    scale: f64::from(output.map_or(1, |output| output.scale)),
                    headroom: 1.0,
                },
                connector,
                gpui: Some((display.id(), bounds)),
                pixels: None,
            }
        })
        .collect()
}

/// Why Wayland can't have the light: no `zwlr_layer_shell_v1`.
fn wayland_unavailable(probe: &wayland::Probe) -> Option<&'static str> {
    (!probe.layer_shell).then_some(NO_LAYER_SHELL)
}

/// Whether this launch takes the compositor to have no layer shell: only a
/// debug build's smoke run with [`NO_LAYER_SHELL_ENV`] in its launch env.
fn layer_shell_hidden(debug: bool, smoke_run: bool, hidden: bool) -> bool {
    debug && smoke_run && hidden
}

/// The compositor probed, with the debug smokes' override.
fn probe_wayland() -> Result<wayland::Probe, String> {
    let mut probe = wayland::probe()?;
    let set = |name: &str| std::env::var(name).is_ok_and(|value| value == "1");
    if layer_shell_hidden(
        cfg!(debug_assertions),
        set(videorc_app_core::smoke::fixture_devices::SMOKE_RUN_ENV),
        set(NO_LAYER_SHELL_ENV),
    ) {
        probe.layer_shell = false;
    }
    Ok(probe)
}

impl LinuxPresenter {
    pub fn new(cx: &mut App) -> Self {
        let server = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match probe_wayland() {
                Ok(probe) => Server::Wayland { probe },
                Err(error) => Server::Missing {
                    reason: format!("{NO_DISPLAY_SERVER} ({error})"),
                },
            }
        } else if std::env::var_os("DISPLAY").is_some() {
            match x11::X11::connect() {
                Ok(x) => Server::X11 { x: Box::new(x) },
                Err(error) => Server::Missing {
                    reason: format!("{NO_DISPLAY_SERVER} ({error})"),
                },
            }
        } else {
            Server::Missing {
                reason: NO_DISPLAY_SERVER.into(),
            }
        };
        let screens = match &server {
            Server::Wayland { probe } => wayland_screens(probe, cx),
            Server::X11 { x } => x.monitors().map(|m| x11_screens(&m)).unwrap_or_default(),
            Server::Missing { .. } => Vec::new(),
        };
        let wayland = matches!(server, Server::Wayland { .. });
        let x11_randr = matches!(&server, Server::X11 { x } if x.randr());
        let shared = Rc::new(RefCell::new(Shared {
            cx: cx.to_async(),
            server,
            screens,
            want: None,
            fading: false,
            shown: None,
            scheduled: false,
            last_error: None,
            opens: 0,
            restack: None,
            #[cfg(test)]
            refuse_opens: None,
            #[cfg(test)]
            open_attempts: 0,
        }));

        // Displays coming and going (plan 263): the screens are read again
        // first, then the controller applies the display rules.
        let displays = wayland.then(|| {
            let weak = Rc::downgrade(&shared);
            cx.observe_displays(move |_, cx| {
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                refresh_wayland(&shared, cx);
                screens_changed(cx);
            })
        });
        if x11_randr {
            let (changed, mut changes) = tokio::sync::mpsc::unbounded_channel::<()>();
            match x11::X11::watch(move || {
                let _ = changed.send(());
            }) {
                Ok(()) => {
                    let weak = Rc::downgrade(&shared);
                    cx.spawn(async move |cx| {
                        while changes.recv().await.is_some() {
                            while changes.try_recv().is_ok() {}
                            if weak.upgrade().is_none() {
                                break;
                            }
                            cx.update(screens_changed);
                        }
                    })
                    .detach();
                }
                Err(error) => {
                    eprintln!("[videorc-app] ring light: no RandR notifications: {error}");
                }
            }
        }
        Self {
            shared,
            _displays: displays,
        }
    }
}

/// The controller applies the display rules (and re-frames the light).
fn screens_changed(cx: &mut App) {
    if let Some(controller) = super::controller(cx) {
        controller.update(cx, |this, cx| this.screens_changed(cx));
    }
}

/// The light's windows didn't open, or its screen can't be framed: nothing
/// is wanted any more, and the controller turns it off with the error (as
/// its own `Core::sync` does for a show that fails at once). `want` goes
/// first, so the controller sees no panel left to fade out.
fn failed_to_show(shared: &Rc<RefCell<Shared>>, error: String, cx: &mut App) {
    {
        let mut state = shared.borrow_mut();
        state.want = None;
        state.fading = false;
        state.last_error = Some(error.clone());
    }
    if let Some(controller) = super::controller(cx) {
        controller.update(cx, |this, cx| {
            this.core.last_error = Some(error);
            if this.core.light.failed_to_show() {
                this.changed(cx);
            } else {
                cx.notify();
            }
        });
    }
}

/// A fade with nothing open to draw it on: the light is simply gone. The
/// controller is already off or lost, so it hears nothing (an error here
/// is not a show's).
fn nothing_to_fade(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    close_all(shared, cx);
    let mut state = shared.borrow_mut();
    state.want = None;
    state.fading = false;
}

/// Wayland: the outputs probed again and GPUI's displays read.
fn refresh_wayland(shared: &Rc<RefCell<Shared>>, cx: &App) {
    let probe = match probe_wayland() {
        Ok(probe) => probe,
        Err(error) => {
            shared.borrow_mut().last_error = Some(error);
            return;
        }
    };
    let screens = wayland_screens(&probe, cx);
    let mut shared = shared.borrow_mut();
    shared.screens = screens;
    shared.server = Server::Wayland { probe };
}

/// The window work, once the controller's update is over.
fn schedule(shared: &Rc<RefCell<Shared>>) {
    let mut state = shared.borrow_mut();
    if state.scheduled {
        return;
    }
    state.scheduled = true;
    let weak = Rc::downgrade(shared);
    state
        .cx
        .spawn(async move |cx| {
            if let Some(shared) = weak.upgrade() {
                cx.update(|cx| reconcile(&shared, cx));
            }
        })
        .detach();
}

/// The frame the wanted light needs on its screen.
fn frame_for(state: &Shared, want: &Want) -> Result<Frame, String> {
    let screen = state
        .screens
        .iter()
        .find(|screen| screen.info.id == want.display)
        .ok_or_else(|| format!("The screen {} is not connected.", want.display))?;
    match &state.server {
        Server::Wayland { probe } => {
            if let Some(reason) = wayland_unavailable(probe) {
                return Err(reason.into());
            }
            let (display, bounds) = screen.gpui.ok_or("GPUI does not know this screen.")?;
            Ok(Frame {
                display: want.display.clone(),
                bounds: Some(bounds),
                gpui_display: Some(display),
                pixels: None,
                compositor: true,
                strips: None,
            })
        }
        Server::X11 { x } => {
            let pixels = screen.pixels.ok_or("RandR does not know this screen.")?;
            let compositor = x.compositor();
            let band = if compositor {
                None
            } else {
                let short = f64::from(pixels.width.min(pixels.height));
                Some((
                    videorc_app_core::ring_light::band_pixels(short, want.look.width),
                    want.look.edges,
                ))
            };
            Ok(Frame {
                display: want.display.clone(),
                bounds: None,
                gpui_display: None,
                pixels: Some(pixels),
                compositor,
                strips: band,
            })
        }
        Server::Missing { reason } => Err(reason.clone()),
    }
}

fn close_all(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let shown = {
        let mut state = shared.borrow_mut();
        state.restack = None;
        state.shown.take()
    };
    if let Some(shown) = shown {
        for light in shown.windows {
            let _ = light
                .handle
                .update(cx, |_, window, _| window.remove_window());
        }
    }
}

/// Makes the windows match what is wanted.
fn reconcile(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let (want, fading) = {
        let mut state = shared.borrow_mut();
        state.scheduled = false;
        (state.want.clone(), state.fading)
    };
    let Some(want) = want else {
        close_all(shared, cx);
        return;
    };
    let lit = want.lit && !fading;
    // Bound first: a borrow in the scrutinee would last through the arms.
    let frame = frame_for(&shared.borrow(), &want);
    let frame = match frame {
        Ok(frame) => frame,
        Err(_) if fading => return nothing_to_fade(shared, cx),
        Err(error) => {
            // The screen changed after the controller's show: nothing can be
            // drawn, so it is not on.
            close_all(shared, cx);
            failed_to_show(shared, error, cx);
            return;
        }
    };

    // The same frame: the look and the lit state go to the open views.
    let open: Option<Vec<WindowHandle<LightView>>> =
        shared.borrow().shown.as_ref().and_then(|shown| {
            (shown.frame == frame).then(|| shown.windows.iter().map(|light| light.handle).collect())
        });
    if let Some(handles) = open {
        let alive = handles.iter().all(|handle| {
            handle
                .update(cx, |view, _, cx| view.set(want.look, lit, cx))
                .is_ok()
        });
        if alive {
            raise(&shared.borrow());
            return;
        }
        // A window went (the compositor closed its layer surface): open
        // them again.
    }
    // A fade never opens windows: a light that is going needs none.
    if fading {
        return nothing_to_fade(shared, cx);
    }

    close_all(shared, cx);
    match open_windows(shared, &frame, &want.look, lit, cx) {
        Ok(shown) => {
            let x11 = shown.windows.iter().any(|light| light.x11.is_some());
            let mut state = shared.borrow_mut();
            state.shown = Some(shown);
            state.last_error = None;
            state.opens += 1;
            drop(state);
            if x11 {
                start_restack(shared, cx);
            }
        }
        // Nothing is drawn, so it is not on (the controller's rule for a
        // show that fails); the window work is asynchronous here.
        Err(error) => failed_to_show(shared, error, cx),
    }
}

fn raise(state: &Shared) {
    if let (Server::X11 { x }, Some(shown)) = (&state.server, &state.shown) {
        let ids: Vec<u32> = shown
            .windows
            .iter()
            .filter_map(|light| light.x11.map(|(id, _)| id))
            .collect();
        x.raise(&ids);
    }
}

/// X11: raised again every 2 s, and opened again when a compositor comes
/// or goes (strips without one, one blended window with one).
fn start_restack(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let weak: Weak<RefCell<Shared>> = Rc::downgrade(shared);
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(RESTACK_EVERY).await;
            let Some(shared) = weak.upgrade() else {
                break;
            };
            let changed = {
                let state = shared.borrow();
                raise(&state);
                match (&state.server, &state.shown) {
                    (Server::X11 { x }, Some(shown)) => x.compositor() != shown.frame.compositor,
                    _ => false,
                }
            };
            if changed {
                schedule(&shared);
            }
        }
    });
    shared.borrow_mut().restack = Some(task);
}

fn open_windows(
    shared: &Rc<RefCell<Shared>>,
    frame: &Frame,
    look: &Look,
    lit: bool,
    cx: &mut App,
) -> Result<Shown, String> {
    #[cfg(test)]
    {
        let mut state = shared.borrow_mut();
        state.open_attempts += 1;
        if let Some(error) = state.refuse_opens.clone() {
            return Err(error);
        }
    }
    if let Some(bounds) = frame.bounds {
        let layer = LayerShellOptions {
            namespace: NAMESPACE.into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            exclusive_zone: Some(px(-1.0)),
            exclusive_edge: None,
            margin: None,
            keyboard_interactivity: KeyboardInteractivity::None,
        };
        let report = SharedReport::default();
        let handle = open_one(
            WindowKind::LayerShell(layer.clone()),
            Bounds::new(point(px(0.0), px(0.0)), bounds.size),
            frame.gpui_display,
            Part::Whole,
            look,
            lit,
            report.clone(),
            cx,
        )
        .map_err(|error| {
            if error
                .downcast_ref::<LayerShellNotSupportedError>()
                .is_some()
            {
                NO_LAYER_SHELL.to_string()
            } else {
                format!("The ring light's window didn't open: {error}")
            }
        })?;
        return Ok(Shown {
            frame: frame.clone(),
            windows: vec![LightWindow {
                part: Part::Whole,
                handle,
                report,
                x11: None,
            }],
            layer: Some(layer),
        });
    }

    let monitor = frame.pixels.ok_or("No monitor to light.")?;
    let parts: Vec<(Part, PixelRect)> = if frame.compositor {
        vec![(Part::Whole, monitor)]
    } else {
        // Four solid strips, the middle left without any window.
        strips(
            (f64::from(monitor.width), f64::from(monitor.height)),
            1.0,
            look.width,
            look.edges,
        )
        .into_iter()
        .map(|strip| {
            (
                Part::Strip(strip.edge),
                PixelRect {
                    x: monitor.x + strip.rect.x.round() as i32,
                    y: monitor.y + strip.rect.y.round() as i32,
                    width: strip.rect.width.round().max(1.0) as u32,
                    height: strip.rect.height.round().max(1.0) as u32,
                },
            )
        })
        .collect()
    };
    let scale = x11_scale_guess();
    let mut windows = Vec::new();
    for (part, rect) in parts {
        let report = SharedReport::default();
        let logical = Bounds::new(
            point(
                px((f64::from(rect.x) / scale) as f32),
                px((f64::from(rect.y) / scale) as f32),
            ),
            size(
                px((f64::from(rect.width) / scale) as f32),
                px((f64::from(rect.height) / scale) as f32),
            ),
        );
        let opened = open_one(
            WindowKind::PopUp,
            logical,
            None,
            part,
            look,
            lit,
            report.clone(),
            cx,
        );
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                for light in windows.drain(..) {
                    let light: LightWindow = light;
                    let _ = light
                        .handle
                        .update(cx, |_, window, _| window.remove_window());
                }
                return Err(format!("The ring light's window didn't open: {error}"));
            }
        };
        let id = handle
            .update(cx, |_, window, _| x11::window_id(window))
            .ok()
            .flatten();
        // GPUI made it 2 px to the right and doesn't stack it: put it on the
        // monitor's exact rectangle, on top, with no input region.
        let placed = {
            let state = shared.borrow();
            match (&state.server, id) {
                (Server::X11 { x }, Some(id)) => x.place(id, rect),
                _ => Err("not an X11 window".into()),
            }
        };
        windows.push(LightWindow {
            part,
            handle,
            report,
            x11: id.map(|id| (id, rect)),
        });
        if let Err(error) = placed {
            for light in windows.drain(..) {
                let _ = light
                    .handle
                    .update(cx, |_, window, _| window.remove_window());
            }
            return Err(format!("The ring light's window wasn't placed: {error}"));
        }
    }
    Ok(Shown {
        frame: frame.clone(),
        windows,
        layer: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn open_one(
    kind: WindowKind,
    bounds: Bounds<Pixels>,
    display_id: Option<gpui::DisplayId>,
    part: Part,
    look: &Look,
    lit: bool,
    report: SharedReport,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<LightView>> {
    let look = *look;
    let layer = matches!(kind, WindowKind::LayerShell(_));
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            show: true,
            kind,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some(crate::APP_ID.into()),
            ..Default::default()
        },
        move |window, cx| {
            if layer {
                // Before GPUI's first buffer: its first commit is the
                // layer-shell handshake and carries none.
                window.set_input_region(Some(&[]));
            }
            cx.new(|_| LightView::new(part, look, lit, report))
        },
    )
}

impl Presenter for LinuxPresenter {
    fn capture_note(&self) -> Option<&'static str> {
        Some(CAPTURE_NOTE)
    }

    fn unavailable_reason(&self) -> Option<String> {
        match &self.shared.borrow().server {
            Server::Wayland { probe } => wayland_unavailable(probe).map(str::to_string),
            Server::X11 { x } => x.unavailable_reason().map(str::to_string),
            Server::Missing { reason } => Some(reason.clone()),
        }
    }

    fn refresh_screens(&mut self) {
        // Wayland's are read with GPUI's context, by the display observer.
        let mut state = self.shared.borrow_mut();
        let monitors = match &state.server {
            Server::X11 { x } => x.monitors(),
            _ => return,
        };
        match monitors {
            Ok(monitors) => state.screens = x11_screens(&monitors),
            Err(error) => state.last_error = Some(error),
        }
    }

    fn screens(&self) -> Vec<ScreenInfo> {
        self.shared
            .borrow()
            .screens
            .iter()
            .map(|screen| screen.info.clone())
            .collect()
    }

    fn show(&mut self, display: &DisplayId, look: &Look, lit: bool) -> Result<(), String> {
        {
            let mut state = self.shared.borrow_mut();
            let want = Want {
                display: display.clone(),
                look: *look,
                lit,
            };
            // What the window work would refuse is refused now, through the
            // controller's own path (no display server, the screen gone, no
            // layer shell, a screen GPUI or RandR doesn't know).
            frame_for(&state, &want)?;
            state.want = Some(want);
            state.fading = false;
            // An error from earlier window work (a screen gone while it was
            // lost) is not this show's: the windows open after the
            // controller's update, and a failure then reaches it through
            // `failed_to_show`.
            state.last_error = None;
        }
        schedule(&self.shared);
        Ok(())
    }

    fn fade_out(&mut self) {
        let mut state = self.shared.borrow_mut();
        if state.want.is_none() {
            return;
        }
        state.fading = true;
        drop(state);
        schedule(&self.shared);
    }

    fn finish_hide(&mut self) {
        let mut state = self.shared.borrow_mut();
        if !state.fading {
            return;
        }
        state.want = None;
        state.fading = false;
        drop(state);
        schedule(&self.shared);
    }

    fn close_now(&mut self) {
        let mut state = self.shared.borrow_mut();
        state.want = None;
        state.fading = false;
        drop(state);
        // At quit there may be no next turn of the loop; GPUI closes its
        // windows with the app anyway.
        schedule(&self.shared);
    }

    fn has_panel(&self) -> bool {
        let state = self.shared.borrow();
        state.want.is_some() || state.shown.is_some()
    }

    fn window_number(&self) -> Option<u32> {
        let state = self.shared.borrow();
        state.shown.as_ref()?.windows.first()?.x11.map(|(id, _)| id)
    }

    fn read_back(&self) -> Value {
        let state = self.shared.borrow();
        let screen = state
            .want
            .as_ref()
            .and_then(|want| state.screens.iter().find(|s| s.info.id == want.display));
        let windows: Vec<Value> = state
            .shown
            .iter()
            .flat_map(|shown| shown.windows.iter())
            .map(|light| {
                let report = light.report.borrow().clone();
                let server = match (&state.server, light.x11) {
                    (Server::X11 { x }, Some((id, _))) => x.read_back(id),
                    _ => Value::Null,
                };
                json!({
                    "part": light.part.id(),
                    "windowId": light.handle.window_id().as_u64(),
                    "placed": light.x11.map(|(_, rect)| rect.json()),
                    "x11": server,
                    "viewport": report.viewport.map(|(w, h)| json!([w, h])),
                    "scale": report.scale,
                    "lightOpacity": report.opacity,
                    "frames": report.frames,
                    "bandPixels": report.band_pixels,
                    "corners": report.corners,
                })
            })
            .collect();
        let layer = state
            .shown
            .as_ref()
            .and_then(|shown| shown.layer.as_ref())
            .map(|layer| {
                let anchors: Vec<&str> = [
                    (Anchor::TOP, "top"),
                    (Anchor::BOTTOM, "bottom"),
                    (Anchor::LEFT, "left"),
                    (Anchor::RIGHT, "right"),
                ]
                .into_iter()
                .filter(|(anchor, _)| layer.anchor.contains(*anchor))
                .map(|(_, name)| name)
                .collect();
                json!({
                    "namespace": layer.namespace,
                    "layer": match layer.layer {
                        Layer::Background => "background",
                        Layer::Bottom => "bottom",
                        Layer::Top => "top",
                        Layer::Overlay => "overlay",
                    },
                    "anchors": anchors,
                    "exclusiveZone": layer.exclusive_zone.map(f32::from),
                    "keyboardInteractivity": match layer.keyboard_interactivity {
                        KeyboardInteractivity::None => "none",
                        KeyboardInteractivity::Exclusive => "exclusive",
                        KeyboardInteractivity::OnDemand => "on-demand",
                    },
                    // Set in `build_root_view` to no rectangles at all.
                    "inputRegion": "empty",
                })
            });
        let frame = state.shown.as_ref().map(|shown| &shown.frame);
        json!({
            "server": state.server.id(),
            "pending": state.scheduled,
            "screen": screen.map(|s| s.info.id.as_str()),
            "connector": screen.map(|s| s.connector.as_str()),
            "requestedSize": frame
                .and_then(|frame| frame.bounds)
                .map(|bounds| json!([f32::from(bounds.size.width), f32::from(bounds.size.height)])),
            "monitor": frame.and_then(|frame| frame.pixels).map(PixelRect::json),
            "compositor": frame.map(|frame| frame.compositor),
            "layerShell": layer,
            "fading": state.fading,
            "opens": state.opens,
            "windows": windows,
            "rootChildren": match &state.server {
                Server::X11 { x } => json!(x.children()),
                _ => Value::Null,
            },
            // The line the popover shows under Screen on Linux (R4).
            "captureNote": CAPTURE_NOTE,
            "lastError": state.last_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compositor_without_layer_shell_is_unavailable_with_the_reason() {
        let gnome = wayland::Probe {
            layer_shell: false,
            outputs: Vec::new(),
        };
        assert_eq!(wayland_unavailable(&gnome), Some(NO_LAYER_SHELL));
        let sway = wayland::Probe {
            layer_shell: true,
            outputs: Vec::new(),
        };
        assert_eq!(wayland_unavailable(&sway), None);
    }

    #[test]
    fn only_a_debug_smoke_run_can_hide_layer_shell() {
        assert!(layer_shell_hidden(true, true, true));
        for (debug, smoke, hidden) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
            (false, false, true),
        ] {
            assert!(!layer_shell_hidden(debug, smoke, hidden));
        }
    }

    #[test]
    fn an_x11_monitor_has_the_id_gpui_gives_the_same_output_on_wayland() {
        let monitors = [
            x11::Monitor {
                name: "DP-1".into(),
                primary: false,
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            x11::Monitor {
                name: "eDP-1".into(),
                primary: true,
                x: 2560,
                y: 0,
                width: 1920,
                height: 1200,
            },
        ];
        let screens = x11_screens(&monitors);
        assert_eq!(
            screens[0].info.id.as_str(),
            Uuid::new_v5(&Uuid::NAMESPACE_DNS, b"DP-1").to_string()
        );
        assert!(!screens[0].info.main && screens[1].info.main);
        assert!(screens[1].info.builtin && !screens[0].info.builtin);
        assert_eq!(
            screens[1].pixels,
            Some(PixelRect {
                x: 2560,
                y: 0,
                width: 1920,
                height: 1200
            })
        );
    }

    /// A Wayland output GPUI knows, 1920x1080 at 1x.
    fn wayland_screen(connector: &str) -> LinuxScreen {
        LinuxScreen {
            info: ScreenInfo {
                id: display_id_of(connector),
                name: connector.into(),
                builtin: false,
                main: true,
                size: (1920.0, 1080.0),
                scale: 1.0,
                headroom: 1.0,
            },
            connector: connector.into(),
            gpui: Some((
                gpui::DisplayId::new(1),
                Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0))),
            )),
            pixels: None,
        }
    }

    /// The presenter's state on a Wayland compositor with layer shell.
    fn wayland_shared(
        screens: Vec<LinuxScreen>,
        cx: &mut gpui::TestAppContext,
    ) -> Rc<RefCell<Shared>> {
        cx.update(|cx| {
            Rc::new(RefCell::new(Shared {
                cx: cx.to_async(),
                server: Server::Wayland {
                    probe: wayland::Probe {
                        layer_shell: true,
                        outputs: Vec::new(),
                    },
                },
                screens,
                want: None,
                fading: false,
                shown: None,
                scheduled: false,
                last_error: None,
                opens: 0,
                restack: None,
                refuse_opens: None,
                open_attempts: 0,
            }))
        })
    }

    /// The app's controller over this presenter, installed the way
    /// `ring_light::install` does, so `failed_to_show` finds it.
    fn install_over(
        shared: &Rc<RefCell<Shared>>,
        cx: &mut gpui::TestAppContext,
    ) -> gpui::Entity<super::super::RingLightController> {
        cx.update(|cx| {
            let presenter = Box::new(LinuxPresenter {
                shared: shared.clone(),
                _displays: None,
            });
            // Never created: the settings are only read (missing is empty).
            let dir = std::env::temp_dir().join("videorc-ring-light-linux-test-unused");
            let controller =
                cx.new(|cx| super::super::RingLightController::new(dir, presenter, cx));
            let panels = super::super::ui::Panels::new(&controller, cx);
            cx.set_global(super::super::RingLightGlobal {
                controller: controller.clone(),
                panels,
            });
            controller
        })
    }

    /// Turns the light on through the controller; it is on before any
    /// window work runs.
    fn turn_on(
        controller: &gpui::Entity<super::super::RingLightController>,
        cx: &mut gpui::TestAppContext,
    ) {
        controller.update(cx, |this, cx| this.set_on(true, cx));
        assert!(controller.read_with(cx, |this, _| this.state().is_on()));
    }

    /// The controller's rule: not on with nothing drawn, no panel left, and
    /// the error where `ring-light-state` reads it.
    fn assert_turned_off_with(
        controller: &gpui::Entity<super::super::RingLightController>,
        shared: &Rc<RefCell<Shared>>,
        error: &str,
        cx: &mut gpui::TestAppContext,
    ) {
        let snapshot = controller.read_with(cx, |this, _| this.core().snapshot());
        assert_eq!(snapshot["state"], "off", "{snapshot}");
        assert_eq!(snapshot["lastError"], error, "{snapshot}");
        assert_eq!(snapshot["panel"], Value::Null, "{snapshot}");
        let state = shared.borrow();
        assert!(state.want.is_none() && !state.fading && state.shown.is_none());
        assert_eq!(state.last_error.as_deref(), Some(error));
    }

    #[gpui::test]
    fn a_window_that_does_not_open_turns_the_light_off_once(cx: &mut gpui::TestAppContext) {
        let refused = "The ring light's window didn't open: refused";
        let shared = wayland_shared(vec![wayland_screen("HEADLESS-1")], cx);
        shared.borrow_mut().refuse_opens = Some(refused.into());
        let controller = install_over(&shared, cx);

        turn_on(&controller, cx);
        cx.run_until_parked();

        assert_turned_off_with(&controller, &shared, refused, cx);
        // Off, not faded out: no second open for a light already off.
        assert_eq!(shared.borrow().open_attempts, 1);
    }

    #[gpui::test]
    fn a_screen_that_cannot_be_framed_by_the_window_work_turns_the_light_off(
        cx: &mut gpui::TestAppContext,
    ) {
        type Break = fn(&mut Shared);
        let cases: [(&str, Break, String); 3] = [
            (
                "GPUI lost the output",
                |state| state.screens[0].gpui = None,
                "GPUI does not know this screen.".into(),
            ),
            (
                "the compositor lost layer shell",
                |state| {
                    state.server = Server::Wayland {
                        probe: wayland::Probe {
                            layer_shell: false,
                            outputs: Vec::new(),
                        },
                    }
                },
                NO_LAYER_SHELL.into(),
            ),
            (
                "the screen went",
                |state| state.screens.clear(),
                format!(
                    "The screen {} is not connected.",
                    display_id_of("HEADLESS-1")
                ),
            ),
        ];
        for (case, break_it, error) in cases {
            let shared = wayland_shared(vec![wayland_screen("HEADLESS-1")], cx);
            let controller = install_over(&shared, cx);

            turn_on(&controller, cx);
            // Between the controller's show and the window work.
            break_it(&mut shared.borrow_mut());
            cx.run_until_parked();

            assert!(shared.borrow().open_attempts == 0, "{case}");
            assert_turned_off_with(&controller, &shared, &error, cx);
        }
    }

    #[gpui::test]
    fn a_light_lost_with_its_screen_stays_lost_without_an_error(cx: &mut gpui::TestAppContext) {
        let shared = wayland_shared(vec![wayland_screen("HEADLESS-1")], cx);
        let controller = install_over(&shared, cx);
        turn_on(&controller, cx);
        cx.run_until_parked();
        assert_eq!(shared.borrow().opens, 1, "the light's window opened");
        assert!(shared.borrow().shown.is_some());

        // The output goes; the display observer reads the screens, then
        // the controller applies the display rules.
        shared.borrow_mut().screens.clear();
        controller.update(cx, |this, cx| this.screens_changed(cx));
        cx.run_until_parked();

        let snapshot = controller.read_with(cx, |this, _| this.core().snapshot());
        assert_eq!(snapshot["state"], "lost", "{snapshot}");
        assert_eq!(snapshot["lastError"], Value::Null, "{snapshot}");
        let state = shared.borrow();
        assert!(state.want.is_none() && !state.fading && state.shown.is_none());
        assert_eq!(state.last_error, None);
        assert_eq!(state.open_attempts, 1, "nothing opened to fade");
    }

    #[gpui::test]
    fn a_show_the_window_work_would_refuse_is_refused_at_once(cx: &mut gpui::TestAppContext) {
        let mut unknown = wayland_screen("HEADLESS-1");
        unknown.gpui = None;
        let id = unknown.info.id.clone();
        let mut presenter = LinuxPresenter {
            shared: wayland_shared(vec![unknown], cx),
            _displays: None,
        };
        let look = Look::of(&videorc_app_core::ring_light::settings::RingLightSettings::default());
        assert_eq!(
            presenter.show(&id, &look, true),
            Err("GPUI does not know this screen.".into())
        );
        presenter.shared.borrow_mut().screens[0].gpui = wayland_screen("HEADLESS-1").gpui;
        presenter.shared.borrow_mut().server = Server::Wayland {
            probe: wayland::Probe {
                layer_shell: false,
                outputs: Vec::new(),
            },
        };
        assert_eq!(presenter.show(&id, &look, true), Err(NO_LAYER_SHELL.into()));
        assert!(!presenter.has_panel(), "nothing is wanted");
    }

    #[gpui::test]
    fn a_show_after_the_screen_came_back_drops_the_stale_not_connected_error(
        cx: &mut gpui::TestAppContext,
    ) {
        let screen = wayland_screen("HEADLESS-2");
        let id = screen.info.id.clone();
        let look = Look::of(&videorc_app_core::ring_light::settings::RingLightSettings::default());
        let mut presenter = LinuxPresenter {
            shared: wayland_shared(Vec::new(), cx),
            _displays: None,
        };

        // The screen is gone: this show's own check fails.
        let gone = presenter.show(&id, &look, true);
        assert_eq!(gone, Err(format!("The screen {id} is not connected.")));

        // Window work while it was lost left that error behind; the screen
        // is back, so the next show is fine and the old error goes.
        {
            let mut state = presenter.shared.borrow_mut();
            state.last_error = Some(format!("The screen {id} is not connected."));
            state.screens = vec![screen];
        }
        assert_eq!(presenter.show(&id, &look, true), Ok(()));
        assert_eq!(presenter.shared.borrow().last_error, None);
        assert!(presenter.shared.borrow().want.is_some());
    }
}

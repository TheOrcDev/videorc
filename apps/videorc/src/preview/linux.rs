//! The Studio preview on Linux (plan 260 S2.3c, lane L5): `videorc-preview`'s
//! element with its Linux presenter, spike S0.3's route. The backend's
//! CPU-composed frames, whole BGRA pixels in its shared-memory ring, are put
//! on the screen by the display server itself: a `wl_subsurface` of the main
//! window's surface on Wayland, a child window on X11. GPUI never redraws per
//! video frame; the slot only places the child where it lays out.
//!
//! Stacking: the child sits **above** GPUI's drawing. The Studio slot draws
//! nothing over the video (its words show only while no frame does, when the
//! child holds no buffer or is hidden), so above needs no transparent main
//! window. Below (#1922's `Stacking::BelowHost`, which needs the window's
//! background transparent and the slot left unpainted) comes with the Scene
//! editor's Linux pass, whose handles draw over the video. X11 is always
//! above.
//!
//! Above also means a dialog drawn over the slot can't cover the video: the
//! docked child hides while one is open (Electron's `overlay-open`). gpui-base
//! traps a dialog's focus in its "Dialog" key context (every kit `Dialog`,
//! the ⌘K palette included), and the Shell says when its first-run overlay
//! shows ([`Preview::set_cover_probe`]). ogre, 2026-11-25: Go Live, the
//! palette's search field and every first-run step sat under the video.
//!
//! Docked or floating: Pop out opens a GPUI window of its own, and the
//! child moves into it at that window's first layout (the presenter builds
//! its child in whichever window it attaches to, without restarting the
//! backend's surface); docking back, or closing the window, moves it home at
//! the Studio slot's next layout. Wayland lets no app keep a window on top
//! or out of capture (`platform::linux`), so the floating window is a
//! normal one there.
//!
//! No child (plan 260 P143, owner decision R2): when the window system
//! refuses the child at start, the same element goes on the CPU route
//! Windows uses (`windows.rs`, route (d)): its frames copied to a mailbox and
//! painted by GPUI as an image, docked or in its own window. The log names
//! the fallback and the child's refusal, the surface's status carries the
//! reason, and the Studio says "Preview runs on the CPU"
//! ([`Preview::runs_on_cpu`]). Only a refused element start still leaves
//! "Preview failed".
//!
//! `VIDEORC_LINUX_PREVIEW_FORCE_CPU=1` (debug builds only) skips the child,
//! so a lab can prove the CPU route on a window system that would take one.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, Entity, FocusHandle, Pixels,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    canvas, div, prelude::*, px, size,
};
use videorc_app_core::{Level, Logger};
use videorc_kit::theme::hsla;
use videorc_kit::tokens::DARK;
use videorc_preview::LayerRect;
use videorc_preview::bounds::WindowGeometry;
use videorc_preview::element::{ElementConfig, Phase, PreviewElement, UiRequest};
use videorc_preview::feed::{FeedConfig, FrameSource};
use videorc_preview::lifecycle::WindowMode;
use videorc_preview::linux::Stacking;
use videorc_protocol::PreviewSurfaceSource;

use super::frame::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, PreviewFrame};
use super::{Preview, PreviewSetup, SLOT_RADIUS, scene, windows, words_card};

/// Where the child is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Host {
    Docked,
    Floating,
}

/// The Linux half: the element, and the watchdog's reset waiting for a
/// window to rebuild the child in.
pub(super) struct Native {
    pub(super) element: PreviewElement,
    /// `reset-native-path` asked for: done at the slot's next layout, where
    /// the window is at hand (the watchdog's request carries none).
    pub(super) reset_pending: bool,
    /// The window the child is in.
    pub(super) host: Host,
    /// The child moves to this host at its next layout (Pop out, dock).
    pub(super) attach_pending: Option<Host>,
    pub(super) floating: Option<WindowHandle<FloatingPreview>>,
    /// Pop out was pressed and the window is opening.
    pub(super) opening: bool,
    /// What is over the docked slot (a dialog, the first-run overlay).
    pub(super) cover: Cover,
    docked_window: AnyWindowHandle,
    parent_window: AnyWindowHandle,
    redraw_parent: tokio::sync::mpsc::Sender<()>,
    visibility_pending: bool,
}

type CoverProbe = Rc<dyn Fn(&App) -> bool>;

/// What covers the docked slot from above, as its canvas or shell probe last saw it.
#[derive(Default)]
pub(super) struct Cover {
    /// A full-window overlay (first-run setup, Go Live) reported by `probe`.
    /// Updated both by `sync_cover_probe` (even when Studio is unmounted) and
    /// by `note_docked_cover`.
    overlay_covered: bool,
    /// A focus-trapping kit dialog over the docked slot (`dialog_focused`).
    dialog_focused: bool,
    /// The element focused at the last look. A dialog moves focus as it
    /// opens and gives it back as it closes, and the key-context path is
    /// the drawn frame's, so a change asks for one more frame to read it.
    focus: Option<FocusHandle>,
    /// An overlay that opens without taking focus (first run, Go Live) is
    /// showing.
    probe: Option<CoverProbe>,
    /// The canvas has looked once. Its first look can come in the window's
    /// first draw, when there is no drawn frame to read a path from (GPUI
    /// asserts on the empty dispatch tree: ogre, 2026-11-26, launch panic).
    primed: bool,
    /// Audit U20: the Studio's empty state is over the slot. The child sits
    /// above the window's drawing, so its picture is covered (as for the
    /// slot's own words) while the empty state shows.
    empty_state: bool,
}

impl Cover {
    fn is_covered(&self) -> bool {
        self.overlay_covered || self.dialog_focused
    }
}

/// gpui-base's modal host traps a dialog's focus in this key context.
const DIALOG_CONTEXT: &str = "Dialog";

/// The focused element is inside a dialog (the drawn frame's path).
fn dialog_focused(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains(DIALOG_CONTEXT))
}

/// Whether the child shows: a closed Preview never does; in its own window
/// it always does; docked, while the Studio page shows the slot fully in
/// view and nothing covers it.
fn child_visible(
    closed: bool,
    floating: bool,
    docked_shown: bool,
    scrolled_away: bool,
    covered: bool,
) -> bool {
    !closed && (floating || (docked_shown && !scrolled_away && !covered))
}

/// Where the child sits against GPUI's drawing (see the module's notes).
const STACKING: Stacking = Stacking::AboveHost;

fn failed(logger: Logger) -> Preview {
    Preview {
        phase: Phase::Fallback,
        mode: WindowMode::Docked,
        docked_shown: true,
        logger,
        native: None,
        frame: None,
        closed: false,
        closed_from: WindowMode::Docked,
        studio: None,
        scrolled_away: false,
        smoke_slots: [None, None],
        output: (1920, 1080),
        cpu: None,
    }
}

/// Debug builds: skip the child and take the CPU route (P143), so a lab can
/// prove it where the window system would take a child.
const FORCE_CPU_ENV: &str = "VIDEORC_LINUX_PREVIEW_FORCE_CPU";

/// `VIDEORC_LINUX_PREVIEW_FORCE_CPU=1` asks for the CPU route.
fn force_cpu_asked(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.trim() == "1")
}

/// Where the preview's frames go from the start.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StartRoute {
    /// The presenter's child, above the window's drawing (S2.3c).
    Child,
    /// GPUI's image over the CPU ring, as on Windows (P143), and why.
    Cpu(String),
}

/// The child first; its refusal, or a debug build's force, takes the CPU
/// route. A forced start never asks the window system for a child.
fn start_route(forced: bool, attach_child: impl FnOnce() -> Result<(), String>) -> StartRoute {
    if forced {
        return StartRoute::Cpu(format!("{FORCE_CPU_ENV}=1 skipped the child (debug build)"));
    }
    match attach_child() {
        Ok(()) => StartRoute::Child,
        Err(refusal) => StartRoute::Cpu(refusal),
    }
}

/// Starts the element and attaches its child to `window` (the main window,
/// where the docked slot lives). A refused child leaves the slot saying the
/// preview failed, with the reason in the log, never a silent downgrade.
pub(super) fn new(setup: PreviewSetup, window: &mut Window, cx: &mut App) -> Entity<Preview> {
    let PreviewSetup {
        runtime,
        backend,
        logger,
        studio,
    } = setup;
    let words_studio = studio.clone();
    let choice = scene::choose(|name| std::env::var(name).ok(), Some((&studio, &runtime)));
    logger.log(
        Level::Info,
        &format!("[preview] the preview shows {}", choice.described),
    );
    let (requests_tx, mut requests_rx) = tokio::sync::mpsc::unbounded_channel::<UiRequest>();
    let notify: Arc<dyn Fn(UiRequest) + Send + Sync> = Arc::new(move |request| {
        let _ = requests_tx.send(request);
    });
    let config = ElementConfig {
        feed: FeedConfig {
            frame_source: FrameSource::CpuRing,
            scene: choice.feed,
            source: PreviewSurfaceSource::Synthetic,
            target_fps: choice.fps,
            record_stats: false,
            logger: logger.clone(),
        },
        canvas: choice.canvas,
        corner_radius: SLOT_RADIUS,
        notify,
        texture: None,
        logger: logger.clone(),
    };
    let mut element = match PreviewElement::start(&runtime, backend, config) {
        Ok(element) => element,
        Err(error) => {
            logger.log(
                Level::Error,
                &format!("[preview] the Linux preview is unavailable: {error}"),
            );
            return cx.new(|_| failed(logger));
        }
    };
    element.set_linux_stacking(STACKING);
    let forced =
        cfg!(debug_assertions) && force_cpu_asked(std::env::var(FORCE_CPU_ENV).ok().as_deref());
    if let StartRoute::Cpu(reason) = start_route(forced, || element.attach(&*window)) {
        // Never a silent downgrade: the log names the fallback and why, and
        // the surface's status carries the reason.
        logger.log(
            Level::Warn,
            &format!(
                "[preview] the Linux presenter could not join the window ({reason}): the preview \
                 runs on the CPU, drawn by GPUI as an image"
            ),
        );
        element.set_native_fallback_reason(Some(reason));
        return cpu_route(element, requests_rx, logger, studio, cx);
    }
    if !element.chrome_supported() {
        // The named fallback: the Scene canvas is a schematic here.
        logger.log(
            Level::Info,
            &format!("[preview] {}", super::X11_SCHEMATIC_REASON),
        );
    }
    let docked_window = window.window_handle();
    let (redraw_parent, mut redraw_requests) = tokio::sync::mpsc::channel(1);
    element.watch_wayland_parent_redraw(redraw_parent.clone());
    let phase = element.status().phase;
    let snapshots = studio.watch();
    let output = super::output_size(&snapshots.borrow());
    cx.new(|cx: &mut Context<Preview>| {
        follow_settings(snapshots, cx);
        // The watchdog's requests for the UI thread (including status phase
        // changes, avoiding a 750 ms wake on steady-state frame-counter ticks).
        cx.spawn(async move |this: WeakEntity<Preview>, cx: &mut AsyncApp| {
            while let Some(request) = requests_rx.recv().await {
                if this
                    .update(cx, |preview, cx| preview.on_linux_request(request, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this: WeakEntity<Preview>, cx: &mut AsyncApp| {
            while redraw_requests.recv().await.is_some() {
                if this
                    .update(cx, |preview, cx| {
                        if let Some(native) = &preview.native {
                            let _ = native
                                .parent_window
                                .update(cx, |_, window, _| window.refresh());
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Preview {
            phase,
            mode: WindowMode::Docked,
            docked_shown: true,
            logger,
            native: Some(Native {
                element,
                reset_pending: false,
                host: Host::Docked,
                attach_pending: None,
                floating: None,
                opening: false,
                cover: Cover::default(),
                docked_window,
                parent_window: docked_window,
                redraw_parent,
                visibility_pending: false,
            }),
            frame: None,
            closed: false,
            closed_from: WindowMode::Docked,
            studio: Some(words_studio),
            scrolled_away: false,
            smoke_slots: [None, None],
            output,
            cpu: None,
        }
    })
}

/// P143: the element on GPUI's image, as on Windows (`windows.rs`): the
/// watchdog's requests and the reader's wakes go to that route's half.
fn cpu_route(
    mut element: PreviewElement,
    requests_rx: tokio::sync::mpsc::UnboundedReceiver<UiRequest>,
    logger: Logger,
    studio: Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
    cx: &mut App,
) -> Entity<Preview> {
    let wakes = windows::attach_image(&mut element, &logger);
    let phase = element.status().phase;
    let snapshots = studio.watch();
    let output = super::output_size(&snapshots.borrow());
    cx.new(|cx: &mut Context<Preview>| {
        follow_settings(snapshots, cx);
        Preview {
            phase,
            mode: WindowMode::Docked,
            docked_shown: true,
            logger,
            native: None,
            frame: None,
            closed: false,
            closed_from: WindowMode::Docked,
            studio: Some(studio),
            scrolled_away: false,
            smoke_slots: [None, None],
            output,
            cpu: Some(windows::cpu_half(element, wakes, requests_rx, cx)),
        }
    })
}

/// A performance check holds the picture: the watchdog stands down. The
/// floating window follows the output's aspect
/// (`setPreviewWindowAspectRatio`): a vertical preset makes it portrait.
fn follow_settings(
    mut snapshots: tokio::sync::watch::Receiver<videorc_app_core::StudioSnapshot>,
    cx: &mut Context<Preview>,
) {
    cx.spawn(async move |this: WeakEntity<Preview>, cx: &mut AsyncApp| {
        while snapshots.changed().await.is_ok() {
            let (held, next) = {
                let snapshot = snapshots.borrow_and_update();
                (
                    super::check_holds_preview(&snapshot),
                    super::output_size(&snapshot),
                )
            };
            if this
                .update(cx, |preview, cx| {
                    preview.set_check_hold(held);
                    preview.set_output_linux(next, cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// The slot lies fully inside the clip its scroll view sets (half a point
/// of slack for rounding).
pub(super) fn fully_inside(clip: Bounds<Pixels>, slot: Bounds<Pixels>) -> bool {
    let slack = 0.5;
    f32::from(slot.origin.x) + slack >= f32::from(clip.origin.x)
        && f32::from(slot.origin.y) + slack >= f32::from(clip.origin.y)
        && f32::from(slot.right()) <= f32::from(clip.right()) + slack
        && f32::from(slot.bottom()) <= f32::from(clip.bottom()) + slack
}

/// The slot's place for the surface's record. Wayland gives no window a
/// screen position, so the origin is the window's own as GPUI knows it.
pub(super) fn geometry_of(window: &Window, slot: Bounds<Pixels>, cx: &App) -> WindowGeometry {
    let bounds = window.bounds();
    let viewport = window.viewport_size();
    let screen_height = window
        .display(cx)
        .map(|display| f64::from(display.bounds().size.height))
        .unwrap_or(0.0);
    WindowGeometry {
        screen_x: f64::from(bounds.origin.x) + f64::from(slot.origin.x),
        screen_y: f64::from(bounds.origin.y) + f64::from(slot.origin.y),
        content_width: f64::from(viewport.width),
        content_height: f64::from(viewport.height),
        screen_height,
        scale_factor: f64::from(window.scale_factor()),
    }
}

/// The child's rect: the slot in the window's logical points (the
/// presenter places a subsurface or child window relative to the window).
fn slot_rect(slot: Bounds<Pixels>) -> LayerRect {
    LayerRect {
        x: f64::from(slot.origin.x),
        y: f64::from(slot.origin.y),
        width: f64::from(slot.size.width),
        height: f64::from(slot.size.height),
    }
}

impl Preview {
    /// A host's slot laid out (the Studio's, or the floating window's): a
    /// child due in this host moves here first, a pending reset rebuilds it,
    /// then the child follows the slot in the same pass. Another host's
    /// layout places nothing.
    pub(super) fn place_linux(
        &mut self,
        host: Host,
        window: &Window,
        slot: Bounds<Pixels>,
        geometry: WindowGeometry,
    ) {
        // The surface record's slot (the smokes' `bounds` and `slot`), noted
        // for either host before anything can return, as macOS's `place`.
        self.smoke_slots[match host {
            Host::Docked => 0,
            Host::Floating => 1,
        }] = Some(slot);
        let mut moved = false;
        let visibility_pending;
        {
            let Some(native) = self.native.as_mut() else {
                return;
            };
            if native.attach_pending == Some(host) {
                native.attach_pending = None;
                match native.element.attach(window) {
                    Ok(()) => {
                        native.host = host;
                        native.parent_window = window.window_handle();
                        native
                            .element
                            .watch_wayland_parent_redraw(native.redraw_parent.clone());
                        moved = true;
                    }
                    Err(error) => self.logger.log(
                        Level::Error,
                        &format!("[preview] the Linux presenter could not move: {error}"),
                    ),
                }
            }
            if native.host != host {
                return;
            }
            if std::mem::take(&mut native.reset_pending) {
                match native.element.reset_native_path(window) {
                    Ok(()) => native
                        .element
                        .watch_wayland_parent_redraw(native.redraw_parent.clone()),
                    Err(error) => self.logger.log(
                        Level::Error,
                        &format!("[preview] reset-native-path failed: {error}"),
                    ),
                }
            }
            native.element.place(slot_rect(slot), geometry);
            visibility_pending = std::mem::take(&mut native.visibility_pending);
        }
        if moved && host == Host::Floating {
            self.mode = WindowMode::Floating;
            self.logger
                .log(Level::Info, "[preview] the Preview is in its own window");
        }
        if moved || visibility_pending {
            self.sync_linux_visibility(true);
        }
    }

    /// The Shell's full-window overlay (first run): the docked child hides
    /// while `probe` says it shows. Dialogs need nothing: their focus says.
    pub fn set_cover_probe(&mut self, probe: impl Fn(&App) -> bool + 'static) {
        if let Some(native) = self.native.as_mut() {
            native.cover.probe = Some(Rc::new(probe));
        }
    }

    /// Evaluates the Shell's cover probe immediately (even when the docked
    /// Studio slot is unmounted, e.g. while First-Run replaces the workspace).
    pub fn sync_cover_probe(&mut self, cx: &mut Context<Self>) {
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let was_covered = native.cover.is_covered();
        native.cover.overlay_covered = native.cover.probe.as_ref().is_some_and(|probe| probe(cx));
        let now_covered = native.cover.is_covered();
        if now_covered == was_covered {
            return;
        }
        self.logger.log(
            Level::Info,
            if now_covered {
                "[preview] a dialog is over the Studio: the docked child hides"
            } else {
                "[preview] nothing is over the Studio: the docked child shows"
            },
        );
        self.apply_linux_visibility();
        cx.notify();
    }

    /// Clears stale dialog-focus cover when leaving the docked host so a
    /// dialog dismissed off-Studio cannot leave the docked child stuck hidden.
    pub(super) fn clear_docked_dialog_cover(&mut self) {
        if let Some(native) = self.native.as_mut() {
            native.cover.dialog_focused = false;
            native.cover.focus = None;
        }
    }

    /// The docked slot's canvas, each frame: is a dialog or the Shell's
    /// overlay over the slot? The child hides while one is.
    pub(super) fn note_docked_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let was_covered = native.cover.is_covered();
        native.cover.overlay_covered = native.cover.probe.as_ref().is_some_and(|probe| probe(cx));
        if !native.cover.primed {
            // No drawn frame yet, maybe: defer `context_stack()` until the next
            // frame, while still honoring the Shell's cover probe immediately.
            native.cover.primed = true;
            window.request_animation_frame();
        } else {
            let focus = window.focused(cx);
            if focus != native.cover.focus {
                // The path below is the drawn frame's: read it again once the
                // new focus is drawn.
                native.cover.focus = focus;
                window.request_animation_frame();
            }
            native.cover.dialog_focused = dialog_focused(window);
        }
        let now_covered = native.cover.is_covered();
        if now_covered == was_covered {
            return;
        }
        self.logger.log(
            Level::Info,
            if now_covered {
                "[preview] a dialog is over the Studio: the docked child hides"
            } else {
                "[preview] nothing is over the Studio: the docked child shows"
            },
        );
        self.apply_linux_visibility();
        cx.notify();
    }

    /// The docked slot went out of (or back into) full view.
    pub(super) fn set_scrolled_away(&mut self, away: bool, cx: &mut Context<Self>) {
        if self.scrolled_away == away {
            return;
        }
        self.scrolled_away = away;
        self.apply_linux_visibility();
        cx.notify();
    }

    pub(super) fn apply_linux_visibility(&mut self) {
        self.sync_linux_visibility(false);
    }

    /// Audit U20: the Studio's empty state shows over the docked slot (or
    /// no longer does).
    pub(super) fn set_linux_empty_cover(&mut self, on: bool) {
        let Some(native) = self.native.as_mut() else {
            return;
        };
        if native.cover.empty_state != on {
            native.cover.empty_state = on;
            self.apply_linux_visibility();
        }
    }

    fn sync_linux_visibility(&mut self, slot_is_current: bool) {
        // P143: the CPU route shows GPUI's image (no child to hide).
        if self.cpu.is_some() {
            self.apply_windows_visibility();
            return;
        }
        let covered = self
            .native
            .as_ref()
            .is_some_and(|native| native.cover.is_covered());
        // A failure or a permission wait in the docked slot covers the
        // child's picture so its words show over any buffer it still holds.
        // Not a host hide: the watchdog keeps judging, so the Preview can
        // recover and Retry can rearm it.
        let empty_state = self
            .native
            .as_ref()
            .is_some_and(|native| native.cover.empty_state);
        let words_cover =
            self.mode == WindowMode::Docked && (self.words_beat_picture() || empty_state);
        let visible = child_visible(
            self.closed,
            self.mode == WindowMode::Floating,
            self.docked_shown,
            self.scrolled_away,
            covered,
        );
        // On screen at all: the docked slot's page shows, or the Preview
        // window is open. A dialog over the slot or a scroll only hides the
        // child; the feed rests when no Preview is on screen.
        let on_screen = !self.closed && (self.mode == WindowMode::Floating || self.docked_shown);
        if let Some(native) = self.native.as_mut() {
            if visible
                && !slot_is_current
                && (!native.element.visible() || native.attach_pending.is_some())
            {
                // A returning slot can be at a different position. Publish
                // its layout before showing the child or resuming the feed.
                native.visibility_pending = true;
                let _ = native.redraw_parent.try_send(());
                return;
            }
            native.visibility_pending = false;
            native.element.set_covered(words_cover);
            native.element.set_visible(visible);
            // A closed Preview presents nothing and the backend renders no
            // preview frames (Electron destroys its host on close).
            native.element.park(self.closed);
            native.element.rest(!on_screen);
        }
    }

    /// Pop out: the window opens once this update has ended (its first draw
    /// places through this entity), and the child moves in at that draw.
    pub(super) fn float_linux(&mut self, cx: &mut Context<Self>) {
        if self.cpu.is_some() {
            self.float_windows(cx);
            return;
        }
        let Some(native) = self.native.as_mut() else {
            return;
        };
        if native.floating.is_some() || native.opening {
            return;
        }
        native.opening = true;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| open_floating(weak, cx));
    }

    /// The floating window opened (or did not): the child is due there.
    fn floated_linux(
        &mut self,
        opened: anyhow::Result<WindowHandle<FloatingPreview>>,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = self.native.as_mut() else {
            // Stopped while the window opened (quit): nothing to show in it.
            if let Ok(handle) = opened {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            return;
        };
        native.opening = false;
        match opened {
            Ok(handle) => {
                native.floating = Some(handle);
                native.attach_pending = Some(Host::Floating);
                let _ = handle.update(cx, |_, window, _| window.refresh());
                // `applyPreviewWindowAspect` on open: the window takes the
                // output's aspect (a vertical preset opens it portrait).
                self.conform_floating_linux(cx);
            }
            Err(error) => self.logger.log(
                Level::Error,
                &format!("[preview] the Preview window did not open: {error:#}"),
            ),
        }
        cx.notify();
    }

    /// The output's size changed (a vertical preset, a new profile): the
    /// floating window takes its aspect, as Electron's
    /// `preview-window:set-aspect-ratio` does.
    pub(super) fn set_output_linux(&mut self, output: (u32, u32), cx: &mut Context<Self>) {
        if self.output == output {
            return;
        }
        self.output = output;
        self.conform_floating_linux(cx);
    }

    /// `conformPreviewWindowToAspect`: the floating window's content takes the
    /// output's aspect now, the width kept and the height derived, or the
    /// display's height taken and the width derived (a vertical preset makes
    /// a portrait window). GPUI resizes the window itself, on X11 and on
    /// Wayland; a compositor may still answer with its own size.
    pub(super) fn conform_floating_linux(&self, cx: &mut Context<Self>) {
        use videorc_app_core::desktop::window_frames::conform_content_to_aspect;
        // The child's window, or the CPU route's (P143).
        let Some(handle) = self.floating_window() else {
            return;
        };
        let (width, height) = self.output;
        if width == 0 || height == 0 {
            return;
        }
        let ratio = f64::from(width) / f64::from(height);
        let planned = handle.update(cx, |_, window, cx| {
            let viewport = window.viewport_size();
            let content = (
                f64::from(f32::from(viewport.width)),
                f64::from(f32::from(viewport.height)),
            );
            // The most content height the display leaves: its usable height
            // less a title bar's worth.
            let room = window
                .display(cx)
                .map(|display| f64::from(f32::from(display.visible_bounds().size.height)) - 48.0)
                .unwrap_or(0.0);
            let size = conform_content_to_aspect(content, ratio, 0.0, room);
            if let Some((new_width, new_height)) = size {
                window.resize(gpui::size(px(new_width as f32), px(new_height as f32)));
            }
            (content, size)
        });
        if let Ok((content, Some(size))) = planned {
            self.logger.log(
                Level::Info,
                &format!(
                    "[preview] the Preview window takes the output's {width}x{height}: \
                     {:.0}x{:.0} -> {:.0}x{:.0}",
                    content.0, content.1, size.0, size.1
                ),
            );
        }
    }

    /// Docks the preview back and closes its window (the Studio's button).
    pub(super) fn dock_linux(&mut self, cx: &mut Context<Self>) {
        if self.cpu.is_some() {
            self.dock_windows(cx);
            return;
        }
        self.return_to_dock_linux();
        if let Some(handle) = self
            .native
            .as_mut()
            .and_then(|native| native.floating.take())
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(frame) = &self.frame {
            frame.docked();
        }
        cx.notify();
    }

    /// The user closed the floating window: the child comes home and the
    /// Preview is closed (P131), as on macOS; it opens in its own window
    /// again.
    pub(super) fn floating_closed_linux(&mut self, cx: &mut Context<Self>) {
        if self.cpu.is_some() {
            self.floating_closed_windows(cx);
            return;
        }
        if let Some(native) = self.native.as_mut() {
            native.floating = None;
        }
        self.return_to_dock_linux();
        self.closed_from = WindowMode::Floating;
        self.closed = true;
        self.apply_linux_visibility();
        if let Some(frame) = &self.frame {
            frame.closed();
        }
        self.logger
            .log(Level::Info, "[preview] the Preview is closed");
        cx.notify();
    }

    /// The child is due in the Studio slot at its next layout.
    pub(super) fn return_to_dock_linux(&mut self) {
        if self.cpu.is_some() {
            self.return_to_dock_windows();
            return;
        }
        if self.mode == WindowMode::Docked {
            return;
        }
        if let Some(native) = self.native.as_mut() {
            native.attach_pending = Some(Host::Docked);
            native.parent_window = native.docked_window;
        }
        self.mode = WindowMode::Docked;
        self.apply_linux_visibility();
        self.logger
            .log(Level::Info, "[preview] the Preview is docked in the Studio");
    }

    /// The watchdog's UI half: place the child again (`present-kick`), or
    /// rebuild it at the slot's next layout (`reset-native-path`).
    fn on_linux_request(&mut self, request: UiRequest, cx: &mut Context<Self>) {
        let Some(native) = self.native.as_mut() else {
            return;
        };
        match request {
            UiRequest::Status(status) => {
                if self.phase != status.phase {
                    self.phase = status.phase;
                    // A failed start hides the docked child, and a retry's
                    // new phase shows it again.
                    self.apply_linux_visibility();
                    cx.notify();
                }
            }
            UiRequest::Kick => native.element.kick(),
            UiRequest::ResetNativePath => {
                native.reset_pending = true;
                cx.notify();
            }
        }
    }

    /// Stops the feed, the watchdog and the presenter, and closes the
    /// floating window, before the backend stops.
    pub(super) fn stop_linux(&mut self, cx: &mut Context<Self>) {
        // P143: the CPU route's half, if it runs.
        self.stop_windows(cx);
        if let Some(mut native) = self.native.take() {
            if let Some(handle) = native.floating.take() {
                if let Some(frame) = &self.frame {
                    frame.quitting();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            native.element.stop();
            self.logger.log(Level::Info, "[preview] stopped");
        }
    }
}

/// Opens the floating Preview window, outside any update of the Preview
/// entity (see [`Preview::float_linux`]), and hands it to the Preview.
fn open_floating(preview: WeakEntity<Preview>, cx: &mut App) {
    let frame = preview
        .upgrade()
        .and_then(|preview| preview.read(cx).frame.clone());
    let bounds = frame
        .as_ref()
        .map(|frame| frame.opening(cx))
        .unwrap_or_else(|| Bounds::centered(None, size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)), cx));
    let builder = preview.clone();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
            titlebar: Some(TitlebarOptions {
                title: Some("Preview".into()),
                ..Default::default()
            }),
            kind: WindowKind::Floating,
            app_id: Some(crate::APP_ID.into()),
            ..Default::default()
        },
        move |window, cx| FloatingPreview::build(builder, frame, window, cx),
    );
    let window = opened.as_ref().ok().copied();
    if preview
        .update(cx, |preview, cx| preview.floated_linux(opened, cx))
        .is_err()
        && let Some(window) = window
    {
        // The Preview went while the window opened (the app is quitting).
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}

/// The floating Preview window on Linux: black, square-cornered, the child
/// placed on its whole content; over it the words the Studio slot would say
/// while no frame shows. It redraws when the Preview notifies, never per
/// frame.
pub(super) struct FloatingPreview {
    preview: WeakEntity<Preview>,
}

impl FloatingPreview {
    fn build(
        preview: WeakEntity<Preview>,
        frame: Option<PreviewFrame>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // On the first frame: the window is mapped by then, and a window
        // manager takes `_NET_WM_STATE` only for a mapped window.
        if frame.as_ref().is_some_and(PreviewFrame::always_on_top) {
            window.on_next_frame(|window, _| {
                let _ = crate::platform::current().set_keep_on_top(window, true);
            });
        }
        let closing = preview.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = closing.update(cx, |preview, cx| preview.floating_closed_linux(cx));
            true
        });
        cx.new(|cx: &mut Context<Self>| {
            if let Some(entity) = preview.upgrade() {
                cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            }
            if let Some(frame) = frame {
                frame.moved(window);
                cx.observe_window_bounds(window, move |_, window, _| frame.moved(window))
                    .detach();
            }
            Self { preview }
        })
    }
}

impl Render for FloatingPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = self
            .preview
            .upgrade()
            .and_then(|preview| preview.read(cx).floating_words());
        let preview = self.preview.clone();
        // The window's one node for the smoke driver's accessibility tree
        // (a window with no named node reads as "not drawn yet" and a click
        // into it waits forever); the video itself is not an a11y element.
        let slot = div()
            .id("preview-window-video")
            .role(gpui::Role::Group)
            .aria_label("Preview")
            .size_full()
            .relative()
            .bg(hsla(DARK.video_ground))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let geometry = geometry_of(window, bounds, cx);
                        let _ = preview.update(cx, |preview, _| {
                            preview.place_linux(Host::Floating, window, bounds, geometry)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        match words {
            Some(words) => slot.child(words_card(words)),
            None => slot,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn the_child_follows_the_slot_in_window_points() {
        let slot = Bounds {
            origin: point(px(240.0), px(56.0)),
            size: size(px(800.0), px(450.0)),
        };
        let rect = slot_rect(slot);
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (240.0, 56.0, 800.0, 450.0)
        );
    }

    #[test]
    fn a_dialog_over_the_studio_hides_the_docked_child_only() {
        // closed, floating, docked_shown, scrolled_away, covered
        assert!(child_visible(false, false, true, false, false));
        // ogre, 2026-11-25: Go Live, ⌘K and first run sat under the video.
        assert!(!child_visible(false, false, true, false, true));
        // Its own window is never under the main window's dialogs.
        assert!(child_visible(false, true, true, false, true));
        assert!(!child_visible(false, false, true, true, false));
        assert!(!child_visible(false, false, false, false, false));
        assert!(!child_visible(true, true, true, false, false));
    }

    /// P143: a refused child takes the CPU route with its refusal as the
    /// reason; a taken one stays the child.
    #[test]
    fn a_refused_child_takes_the_cpu_route_and_names_why() {
        assert_eq!(start_route(false, || Ok(())), StartRoute::Child);
        assert_eq!(
            start_route(false, || Err("no wl_subcompositor".to_string())),
            StartRoute::Cpu("no wl_subcompositor".to_string())
        );
    }

    #[test]
    fn a_forced_start_never_asks_for_a_child() {
        let route = start_route(true, || panic!("the child was asked for"));
        let StartRoute::Cpu(reason) = route else {
            panic!("a forced start stays on the child: {route:?}");
        };
        assert!(reason.contains(FORCE_CPU_ENV), "{reason}");
    }

    #[test]
    fn only_a_one_forces_the_cpu_route() {
        assert!(force_cpu_asked(Some("1")));
        assert!(force_cpu_asked(Some(" 1\n")));
        assert!(!force_cpu_asked(None));
        assert!(!force_cpu_asked(Some("")));
        assert!(!force_cpu_asked(Some("0")));
        assert!(!force_cpu_asked(Some("true")));
    }

    #[test]
    fn cover_tracks_overlay_and_dialog_independently() {
        let mut cover = Cover::default();
        assert!(!cover.is_covered());
        cover.overlay_covered = true;
        assert!(cover.is_covered());
        cover.dialog_focused = true;
        assert!(cover.is_covered());
        cover.overlay_covered = false;
        assert!(cover.is_covered());
        cover.dialog_focused = false;
        assert!(!cover.is_covered());
    }
}

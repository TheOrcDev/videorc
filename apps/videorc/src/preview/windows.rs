//! The Studio preview on Windows (plan 260 S2.3b, route (d), B1):
//! `videorc-preview`'s element with its GPUI image presenter. The backend's
//! CPU-composed frames, whole BGRA pixels in its shared-memory ring, are
//! copied by the ring's reader into a one-frame mailbox
//! (`videorc_preview::gpui_image`), and this module paints the mailbox's
//! newest frame as a GPUI `RenderImage`. No native surface and no GPUI
//! patch: GPUI draws the video itself, in the slot's place in its tree.
//!
//! Drawn by GPUI, the video is under everything GPUI draws over it: a
//! dialog, the ⌘K palette and first run cover it with no hiding, and a
//! scroll view clips it. So unlike Linux's child (`linux.rs`) there is no
//! cover probe, no scrolled-away hiding and no stacking.
//!
//! Per frame only the image's own small entity ([`PreviewImage`]) notifies,
//! never the Preview, so the Preview's observers don't redraw per frame.
//! The reader wakes the UI through an "at most one wake in flight" gate
//! ([`WakeGate`]); a frame the UI didn't take yet is replaced in the
//! mailbox (latest wins), never queued.
//!
//! Docked or floating: one presenter serves both. Pop out opens a GPUI
//! window of its own that paints the same image; docking back, or closing
//! that window, paints it in the Studio slot again. Closing the window
//! closes the Preview (P131), as on macOS and Linux.
//!
//! Linux runs this route too where the window system takes no child (plan
//! 260 P143, `linux.rs`): the same element, its frames on GPUI's image
//! instead, held in the Preview's `cpu` half ([`Preview::cpu_native`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, Corners, Entity, ObjectFit, Pixels, RenderImage,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    canvas, div, prelude::*, px, size,
};
use tokio::sync::mpsc::UnboundedReceiver;
use videorc_app_core::{Level, Logger};
use videorc_kit::theme::hsla;
use videorc_kit::tokens::DARK;
use videorc_preview::LayerRect;
use videorc_preview::bounds::WindowGeometry;
#[cfg(not(target_os = "linux"))]
use videorc_preview::element::{ElementConfig, Phase};
use videorc_preview::element::{PreviewElement, UiRequest};
#[cfg(not(target_os = "linux"))]
use videorc_preview::feed::{FeedConfig, FrameSource};
use videorc_preview::gpui_image::ImageFrame;
use videorc_preview::lifecycle::WindowMode;
#[cfg(not(target_os = "linux"))]
use videorc_protocol::PreviewSurfaceSource;

use crate::screens::chat_media::release_render_image;

use super::frame::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, PreviewFrame};
use super::{Preview, words_card};
#[cfg(not(target_os = "linux"))]
use super::{PreviewSetup, SLOT_RADIUS, scene};

#[cfg(not(target_os = "linux"))]
type AppStudio = videorc_app_core::Studio<videorc_app_core::BackendClient>;

/// The presenter's name in the log: Windows' own, or Linux's CPU route.
#[cfg(not(target_os = "linux"))]
const PRESENTER: &str = "Windows";
#[cfg(target_os = "linux")]
const PRESENTER: &str = "CPU";

/// Where the image is painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Host {
    Docked,
    Floating,
}

impl Host {
    /// The host that paints the image in `mode`.
    fn of(mode: WindowMode) -> Self {
        match mode {
            WindowMode::Docked => Self::Docked,
            WindowMode::Floating => Self::Floating,
        }
    }
}

/// The Windows half: the element, the image it paints, and the floating
/// window.
pub(super) struct Native {
    pub(super) element: PreviewElement,
    /// The newest frame as a GPUI image, in its own entity.
    pub(super) image: Entity<PreviewImage>,
    /// The rect and geometry last handed to the element: the slot's canvas
    /// runs on every draw (each video frame redraws the window), and the
    /// element hears only a change.
    placed: Option<(LayerRect, WindowGeometry)>,
    pub(super) floating: Option<WindowHandle<FloatingPreview>>,
    /// Pop out was pressed and the window is opening.
    pub(super) opening: bool,
    /// A frame that didn't make an image was logged (once: the mailbox
    /// already refuses bad sizes by name, so this is not expected).
    undrawable_logged: bool,
}

/// At most one UI wake in flight: the reader thread arms it per frame, and
/// only the arm that finds it clear sends a wake. The UI clears it before it
/// takes the mailbox's frame, so a frame handed over after the take wakes
/// it again.
#[derive(Debug, Default)]
pub(crate) struct WakeGate {
    pending: AtomicBool,
}

impl WakeGate {
    /// True when this arm should send the wake.
    pub(crate) fn arm(&self) -> bool {
        !self.pending.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// Whether the image shows: a closed Preview never does; in its own window
/// it always does; docked, while the Studio page shows the slot. Dialogs
/// and scroll views need no rule: GPUI draws them over the image and clips
/// it.
fn image_visible(closed: bool, floating: bool, docked_shown: bool) -> bool {
    !closed && (floating || docked_shown)
}

/// The newest frame as a GPUI image. The mailbox's bytes are tight BGRA,
/// which is what `RenderImage` holds (`talk_show_host.rs` builds its frames
/// the same way); `RgbaImage` is only the container. The Library's player
/// paints its frames the same way on Windows (gap B5).
pub(crate) fn render_image(frame: ImageFrame) -> Option<Arc<RenderImage>> {
    image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
        .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

#[cfg(not(target_os = "linux"))]
fn failed(logger: Logger, studio: Arc<AppStudio>) -> Preview {
    Preview {
        phase: Phase::Fallback,
        mode: WindowMode::Docked,
        docked_shown: true,
        logger,
        native: None,
        frame: None,
        output: (1920, 1080),
        closed: false,
        closed_from: WindowMode::Docked,
        studio: Some(studio),
        smoke_slots: [None, None],
    }
}

/// Starts the element on the CPU ring with its image presenter attached.
/// A refused start leaves the slot saying the preview failed, with the
/// reason in the log, never a silent downgrade; the app's scene follower
/// commits the Studio's scene then (`Preview::element_started`), as the
/// feed would have.
#[cfg(not(target_os = "linux"))]
pub(super) fn new(setup: PreviewSetup, cx: &mut App) -> Entity<Preview> {
    let PreviewSetup {
        runtime,
        backend,
        logger,
        studio,
    } = setup;
    let choice = scene::choose(|name| std::env::var(name).ok(), Some((&studio, &runtime)));
    logger.log(
        Level::Info,
        &format!("[preview] the preview shows {}", choice.described),
    );
    let (requests_tx, requests_rx) = tokio::sync::mpsc::unbounded_channel::<UiRequest>();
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
                &format!("[preview] the Windows preview is unavailable: {error}"),
            );
            // Without the feed nothing commits the Studio's scene: the app
            // runs its scene follower when it sees no element started
            // (`Preview::element_started`, `follow_scene_without_preview`).
            return cx.new(|_| failed(logger, studio));
        }
    };
    let wakes = attach_image(&mut element, &logger);
    let phase = element.status().phase;
    let mut snapshots = studio.watch();
    let output = super::output_size(&snapshots.borrow());
    cx.new(|cx: &mut Context<Preview>| {
        // A performance check holds the picture: the watchdog stands down.
        // The floating window follows the output's aspect
        // (`setPreviewWindowAspectRatio`): a vertical preset makes it
        // portrait (gap L3).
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
                        preview.set_output_windows(next, cx);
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
            native: Some(cpu_half(element, wakes, requests_rx, cx)),
            frame: None,
            output,
            closed: false,
            closed_from: WindowMode::Docked,
            studio: Some(studio),
            smoke_slots: [None, None],
        }
    })
}

/// The reader's wakes for the UI: at most one in flight ([`WakeGate`]).
pub(super) struct Wakes {
    gate: Arc<WakeGate>,
    rx: UnboundedReceiver<()>,
}

/// Hands a started element's frames to its image presenter: the waker
/// first, so the first frame finds it, then the attach. A refused attach
/// is the log's; the element names the fallback in its status and the slot
/// says the preview failed until a reset attaches the presenter.
pub(super) fn attach_image(element: &mut PreviewElement, logger: &Logger) -> Wakes {
    let gate = Arc::new(WakeGate::default());
    let (wake_tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let arming = gate.clone();
    element.image_presenter().set_waker(Some(Arc::new(move || {
        if arming.arm() {
            let _ = wake_tx.send(());
        }
    })));
    if let Err(error) = element.attach_image() {
        logger.log(
            Level::Error,
            &format!("[preview] the {PRESENTER} presenter could not attach: {error}"),
        );
    }
    Wakes { gate, rx }
}

/// The route's UI half, built in the Preview's entity: the image, the
/// watchdog's requests and the reader's wakes.
pub(super) fn cpu_half(
    element: PreviewElement,
    wakes: Wakes,
    mut requests_rx: UnboundedReceiver<UiRequest>,
    cx: &mut Context<Preview>,
) -> Native {
    let Wakes {
        gate,
        rx: mut wake_rx,
    } = wakes;
    let image = cx.new(|cx| PreviewImage::new(0.0, cx));
    // The watchdog's requests for the UI thread (including status phase
    // changes, avoiding a 750 ms wake on steady-state frame-counter ticks).
    cx.spawn(async move |this: WeakEntity<Preview>, cx: &mut AsyncApp| {
        while let Some(request) = requests_rx.recv().await {
            if this
                .update(cx, |preview, cx| preview.on_windows_request(request, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    // The reader's wakes: paint the mailbox's newest frame. The channel
    // closes when the presenter goes (stop), and the loop with it.
    cx.spawn(async move |this: WeakEntity<Preview>, cx: &mut AsyncApp| {
        while wake_rx.recv().await.is_some() {
            gate.clear();
            if this
                .update(cx, |preview, cx| preview.paint_latest(cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    Native {
        element,
        image,
        placed: None,
        floating: None,
        opening: false,
        undrawable_logged: false,
    }
}

/// The slot's place for the surface's record: its window's content origin
/// on the screen plus the slot's. A native title bar above the content (the
/// Preview window's) is the frame's height the viewport doesn't have.
pub(super) fn geometry_of(window: &Window, slot: Bounds<Pixels>, cx: &App) -> WindowGeometry {
    let bounds = window.bounds();
    let viewport = window.viewport_size();
    let screen_height = window
        .display(cx)
        .map(|display| f64::from(display.bounds().size.height))
        .unwrap_or(0.0);
    let title_bar = (f64::from(bounds.size.height) - f64::from(viewport.height)).max(0.0);
    WindowGeometry {
        screen_x: f64::from(bounds.origin.x) + f64::from(slot.origin.x),
        screen_y: f64::from(bounds.origin.y) + title_bar + f64::from(slot.origin.y),
        content_width: f64::from(viewport.width),
        content_height: f64::from(viewport.height),
        screen_height,
        scale_factor: f64::from(window.scale_factor()),
    }
}

/// The image's rect: the slot in its window's logical points.
fn slot_rect(slot: Bounds<Pixels>) -> LayerRect {
    LayerRect {
        x: f64::from(slot.origin.x),
        y: f64::from(slot.origin.y),
        width: f64::from(slot.size.width),
        height: f64::from(slot.size.height),
    }
}

impl Preview {
    /// A host's slot laid out (the Studio's, or the floating window's): the
    /// element follows the slot that paints the image now. Another host's
    /// layout places nothing.
    pub(super) fn place_windows(
        &mut self,
        host: Host,
        slot: Bounds<Pixels>,
        geometry: WindowGeometry,
    ) {
        self.smoke_slots[match host {
            Host::Docked => 0,
            Host::Floating => 1,
        }] = Some(slot);
        if Host::of(self.mode) != host {
            return;
        }
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        let rect = slot_rect(slot);
        if native.placed == Some((rect, geometry)) {
            return;
        }
        native.placed = Some((rect, geometry));
        native.element.place(rect, geometry);
    }

    /// The image moves to the host that paints it now (`self.mode`): the
    /// presenter is handed over again (harmless when it already presents),
    /// and that host's next layout places it.
    fn attach_windows(&mut self) {
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        native.placed = None;
        if let Err(error) = native.element.attach_image() {
            self.logger.log(
                Level::Error,
                &format!("[preview] the {PRESENTER} presenter could not move: {error}"),
            );
        }
    }

    /// The reader handed a frame over (or a kick asked for a repaint): the
    /// mailbox's newest frame becomes the image. Only the image's entity
    /// notifies.
    fn paint_latest(&mut self, cx: &mut Context<Self>) {
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        let image = native.image.clone();
        let Some(frame) = native.element.image_presenter().take_latest() else {
            // A kick with no new frame: draw the image held again.
            image.update(cx, |_, cx| cx.notify());
            return;
        };
        let (frame_id, width, height, bytes) = (
            frame.frame_id,
            frame.width,
            frame.height,
            frame.pixels.len(),
        );
        match render_image(frame) {
            Some(next) => image.update(cx, |image, cx| image.show(Some(next), cx)),
            None => {
                if !std::mem::replace(&mut native.undrawable_logged, true) {
                    self.logger.log(
                        Level::Warn,
                        &format!(
                            "[preview] frame {frame_id} doesn't make an image: {width}x{height} \
                             with {bytes} bytes"
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn apply_windows_visibility(&mut self) {
        let visible = image_visible(
            self.closed,
            self.mode == WindowMode::Floating,
            self.docked_shown,
        );
        let closed = self.closed;
        if let Some(native) = self.cpu_slot().as_mut() {
            native.element.set_visible(visible);
            // A closed Preview presents nothing and the backend renders no
            // preview frames (Electron destroys its host on close).
            native.element.park(closed);
            // No Preview on screen: the feed rests after a short hold.
            native.element.rest(!visible);
        }
    }

    /// Pop out: the window opens once this update has ended (its first draw
    /// places through this entity).
    pub(super) fn float_windows(&mut self, cx: &mut Context<Self>) {
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        if native.floating.is_some() || native.opening {
            return;
        }
        native.opening = true;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| open_floating(weak, cx));
    }

    /// The floating window opened (or did not): it paints the image now.
    fn floated_windows(
        &mut self,
        opened: anyhow::Result<WindowHandle<FloatingPreview>>,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = self.cpu_slot().as_mut() else {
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
                self.mode = WindowMode::Floating;
                self.attach_windows();
                self.apply_windows_visibility();
                self.logger
                    .log(Level::Info, "[preview] the Preview is in its own window");
                // Its first draw happened while the image was docked: draw
                // again to place and paint it.
                let _ = handle.update(cx, |_, window, _| window.refresh());
                // `applyPreviewWindowAspect` on open, as Linux's child window.
                #[cfg(target_os = "linux")]
                self.conform_floating_linux(cx);
                #[cfg(not(target_os = "linux"))]
                self.conform_floating_windows(cx);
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
    #[cfg(not(target_os = "linux"))]
    fn set_output_windows(&mut self, output: (u32, u32), cx: &mut Context<Self>) {
        if self.output == output {
            return;
        }
        self.output = output;
        self.conform_floating_windows(cx);
    }

    /// `applyPreviewWindowAspect` on Windows (gap L3): the floating window's
    /// content takes the output's aspect now (`conformPreviewWindowToAspect`:
    /// the width kept and the height derived, or the display's height taken
    /// and the width derived), and its drag-resizes keep it
    /// (`setAspectRatio`, `WM_SIZING`). The image fills the whole content
    /// under Windows' own title bar, so no bar counts in the aspect.
    #[cfg(not(target_os = "linux"))]
    fn conform_floating_windows(&self, cx: &mut Context<Self>) {
        use videorc_app_core::desktop::window_frames::{
            aspect_min_content, conform_content_to_aspect, fit_min_content_to_room,
            preview_min_content_size,
        };
        let Some(handle) = self.cpu_native().and_then(|native| native.floating) else {
            return;
        };
        let (width, height) = self.output;
        if width == 0 || height == 0 {
            return;
        }
        let ratio = f64::from(width) / f64::from(height);
        // Electron's least size, kept above the window's own
        // (`window_min_size`), so the lock never fights it.
        let electron = preview_min_content_size(ratio, 0.0);
        let min = aspect_min_content(
            ratio,
            (
                electron.0.max(f64::from(MIN_WIDTH)),
                electron.1.max(f64::from(MIN_HEIGHT)),
            ),
        );
        let platform = crate::platform::current();
        let planned = handle.update(cx, |_, window, _| {
            // The most content height the monitor leaves: its work area less
            // this window's real frame (GPUI's bounds are the client area).
            let room = platform.content_room(window);
            // A minimum taller than the room (9:16 on a small screen at
            // 125 %) would push the window off it: it fits the room instead.
            let min = fit_min_content_to_room(min, ratio, *room.as_ref().unwrap_or(&0.0));
            let locked =
                platform.lock_content_aspect(window, (f64::from(width), f64::from(height)), min);
            let viewport = window.viewport_size();
            let content = (
                f64::from(f32::from(viewport.width)),
                f64::from(f32::from(viewport.height)),
            );
            let resize = room.and_then(|room| {
                conform_content_to_aspect(content, ratio, 0.0, room)
                    .map(|size| platform.content_resize(window, size).map(|run| (size, run)))
                    .transpose()
            });
            (locked, content, resize)
        });
        let Ok((locked, content, resize)) = planned else {
            return;
        };
        if let Err(error) = locked {
            self.logger.log(
                Level::Warn,
                &format!("[preview] the Preview window's aspect lock didn't apply: {error}"),
            );
        }
        match resize {
            Ok(Some((size, run))) => {
                self.logger.log(
                    Level::Info,
                    &format!(
                        "[preview] the Preview window takes the output's {width}x{height}: \
                         {:.0}x{:.0} -> {:.0}x{:.0}",
                        content.0, content.1, size.0, size.1
                    ),
                );
                // Outside this update: Windows tells GPUI the new size at
                // once, which GPUI can't take while it is borrowed. The
                // window moves back inside its work area if it would run off.
                cx.foreground_executor()
                    .spawn(async move { run() })
                    .detach();
            }
            Ok(None) => {}
            Err(error) => self.logger.log(
                Level::Warn,
                &format!("[preview] the Preview window can't take the output's aspect: {error}"),
            ),
        }
    }

    /// Docks the preview back and closes its window (the Studio's button).
    pub(super) fn dock_windows(&mut self, cx: &mut Context<Self>) {
        self.return_to_dock_windows();
        if let Some(handle) = self
            .cpu_slot()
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

    /// The user closed the floating window: the image comes home and the
    /// Preview is closed (P131), as on macOS and Linux; it opens in its own
    /// window again.
    pub(super) fn floating_closed_windows(&mut self, cx: &mut Context<Self>) {
        if let Some(native) = self.cpu_slot().as_mut() {
            native.floating = None;
        }
        self.return_to_dock_windows();
        self.closed_from = WindowMode::Floating;
        self.closed = true;
        self.apply_windows_visibility();
        if let Some(frame) = &self.frame {
            frame.closed();
        }
        self.logger
            .log(Level::Info, "[preview] the Preview is closed");
        cx.notify();
    }

    /// The Studio slot paints the image from its next layout.
    pub(super) fn return_to_dock_windows(&mut self) {
        if self.mode == WindowMode::Docked {
            return;
        }
        self.mode = WindowMode::Docked;
        self.attach_windows();
        self.apply_windows_visibility();
        self.logger
            .log(Level::Info, "[preview] the Preview is docked in the Studio");
    }

    /// `reset-native-path` (the watchdog's, or Retry preview's): the feed
    /// gets a fresh surface and the presenter is handed over again, now (no
    /// window to wait for). The held image goes, so the slot says what the
    /// phase says until the new surface's first frame.
    pub(super) fn reset_windows(&mut self, cx: &mut Context<Self>) {
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        native.placed = None;
        let reset = native.element.reset_image_path();
        let image = native.image.clone();
        if let Err(error) = reset {
            self.logger.log(
                Level::Error,
                &format!("[preview] reset-native-path failed: {error}"),
            );
        }
        image.update(cx, |image, cx| image.show(None, cx));
        cx.notify();
    }

    /// Retry preview on this route: the contract re-armed and the path
    /// rebuilt now (no window to wait for). False without the route.
    pub(super) fn retry_cpu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(native) = self.cpu_slot().as_mut() else {
            return false;
        };
        native.element.rearm();
        self.reset_windows(cx);
        true
    }

    /// The watchdog's UI half: paint again (`present-kick`), or rebuild the
    /// path (`reset-native-path`).
    fn on_windows_request(&mut self, request: UiRequest, cx: &mut Context<Self>) {
        let Some(native) = self.cpu_slot().as_mut() else {
            return;
        };
        match request {
            UiRequest::Status(status) => {
                self.logger
                    .log(Level::Info, &format!("[preview] {}", status.describe()));
                if self.phase != status.phase {
                    self.phase = status.phase;
                    cx.notify();
                }
            }
            UiRequest::Kick => native.element.kick(),
            UiRequest::ResetNativePath => self.reset_windows(cx),
        }
    }

    /// Stops the feed, the watchdog and the presenter, lets the image go,
    /// and closes the floating window, before the backend stops.
    pub(super) fn stop_windows(&mut self, cx: &mut Context<Self>) {
        if let Some(mut native) = self.cpu_slot().take() {
            if let Some(handle) = native.floating.take() {
                if let Some(frame) = &self.frame {
                    frame.quitting();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            native.image.update(cx, |image, cx| image.show(None, cx));
            native.element.stop();
            self.logger.log(Level::Info, "[preview] stopped");
        }
    }
}

/// The newest frame as a GPUI image: the one thing that redraws per video
/// frame. Drawn over the slot's words, on the video ground, so the words
/// show only while no frame does (as Linux's child above them). The
/// Library's player draws its recording with it on Windows (gap B5).
///
/// Every frame it lets go leaves GPUI's sprite atlas through
/// [`release_render_image`] (deferred, so the window being updated is not
/// skipped), and the entity's release lets its last frame go the same way:
/// a closed or dropped player keeps no frame (#3160's VM soak: about 6 MB
/// per open before).
pub(crate) struct PreviewImage {
    image: Option<Arc<RenderImage>>,
    /// The slot's corner radius (the player's slot is rounded; the
    /// Preview's square), so the ground never squares a rounded slot.
    radius: f32,
    #[cfg(test)]
    painted: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

impl PreviewImage {
    /// An image layer for a slot with corners of `radius` (0: square).
    pub(crate) fn new(radius: f32, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this: &mut Self, cx| {
            if let Some(image) = this.image.take() {
                release_render_image(image, cx);
            }
        })
        .detach();
        Self {
            image: None,
            radius,
            #[cfg(test)]
            painted: std::rc::Rc::new(std::cell::Cell::new(None)),
        }
    }

    /// Swaps the image in; the one it replaces leaves every window's atlas.
    pub(crate) fn show(&mut self, next: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if let Some(before) = std::mem::replace(&mut self.image, next) {
            release_render_image(before, cx);
        }
        #[cfg(test)]
        self.painted.set(None);
        cx.notify();
    }

    /// Whether a frame is held (drawn while the host shows the slot).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn holds_image(&self) -> bool {
        self.image.is_some()
    }
}

/// The contain-fit bounds for `image` inside `slot`, or `None` when either
/// side is empty.
fn contain_image_bounds(slot: Bounds<Pixels>, image: &RenderImage) -> Option<Bounds<Pixels>> {
    if image.frame_count() == 0 || slot.size.width <= px(0.0) || slot.size.height <= px(0.0) {
        return None;
    }
    let image_size = image.size(0);
    if image_size.width.0 <= 0 || image_size.height.0 <= 0 {
        return None;
    }
    Some(ObjectFit::Contain.get_bounds(slot, image_size))
}

impl Render for PreviewImage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let layer = div().absolute().top_0().left_0().size_full();
        match &self.image {
            Some(image) => {
                let image = image.clone();
                let radius = px(self.radius);
                #[cfg(test)]
                let painted = self.painted.clone();
                // Paint directly onto a `size_full` canvas instead of `img()`:
                // `gpui::Img::request_layout` sets `style.aspect_ratio` from
                // the frame, and Taffy's `compute_leaf_layout` then expands
                // height to `max(slot_h, slot_w / frame_aspect)` (e.g.
                // 728x409.5 inside the player's 728x300 slot), cropping the
                // bottom under `overflow_hidden` (#3322).
                layer.rounded(radius).bg(hsla(DARK.video_ground)).child(
                    div()
                        .debug_selector(|| "preview-image-frame".into())
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    let Some(fitted) = contain_image_bounds(bounds, &image) else {
                                        return;
                                    };
                                    #[cfg(test)]
                                    painted.set(Some(fitted));
                                    let _ = window.paint_image(
                                        bounds,
                                        fitted,
                                        Corners::all(radius),
                                        image.clone(),
                                        0,
                                        false,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            None => layer,
        }
    }
}

/// Opens the floating Preview window, outside any update of the Preview
/// entity (see [`Preview::float_windows`]), and hands it to the Preview.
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
            // A normal window, as macOS's and Electron's.
            kind: WindowKind::Normal,
            app_id: Some(crate::APP_ID.into()),
            ..Default::default()
        },
        move |window, cx| FloatingPreview::build(builder, frame, window, cx),
    );
    let window = opened.as_ref().ok().copied();
    if preview
        .update(cx, |preview, cx| preview.floated_windows(opened, cx))
        .is_err()
        && let Some(window) = window
    {
        // The Preview went while the window opened (the app is quitting).
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}

/// The floating Preview window on Windows: black, square-cornered, the
/// image contain-fit on its whole content; under it the words the Studio
/// slot would say while no frame shows. The window itself redraws when the
/// Preview notifies; the image redraws per frame.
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
        if frame.as_ref().is_some_and(PreviewFrame::always_on_top) {
            let _ = crate::platform::current().set_keep_on_top(window, true);
        }
        let closing = preview.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = closing.update(cx, |preview, cx| preview.floating_closed_windows(cx));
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
        let (words, image) = self
            .preview
            .upgrade()
            .map(|preview| {
                let preview = preview.read(cx);
                let image = preview
                    .cpu_native()
                    .filter(|_| preview.mode == WindowMode::Floating)
                    .map(|native| native.image.clone());
                (preview.floating_words(), image)
            })
            .unwrap_or((None, None));
        let preview = self.preview.clone();
        let mut slot = div()
            .size_full()
            .relative()
            .bg(hsla(DARK.video_ground))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let geometry = geometry_of(window, bounds, cx);
                        let _ = preview.update(cx, |preview, _| {
                            preview.place_windows(Host::Floating, bounds, geometry)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        // Linux: the window's one named node for the smoke driver, as the
        // child's window has (`linux.rs`): a window with none reads as "not
        // drawn yet". The video itself is not an a11y element.
        #[cfg(target_os = "linux")]
        {
            slot = slot.child(
                div()
                    .id("preview-window-video")
                    .role(gpui::Role::Group)
                    .aria_label("Preview")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            );
        }
        if let Some(words) = words {
            slot = slot.child(words_card(words));
        }
        if let Some(image) = image {
            slot = slot.child(image);
        }
        slot
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn the_image_follows_the_slot_in_window_points() {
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
    fn the_image_shows_unless_closed_or_off_the_studio_page() {
        // closed, floating, docked_shown
        assert!(image_visible(false, false, true));
        assert!(image_visible(false, true, false));
        assert!(!image_visible(false, false, false));
        assert!(!image_visible(true, true, true));
        assert!(!image_visible(true, false, true));
    }

    #[test]
    fn at_most_one_wake_is_in_flight() {
        let gate = WakeGate::default();
        assert!(gate.arm());
        // Frames handed over before the UI ran send no more wakes.
        assert!(!gate.arm());
        assert!(!gate.arm());
        // The UI clears before it takes: the next frame wakes it again.
        gate.clear();
        assert!(gate.arm());
    }

    /// A window holding the image layer, as the player's slot does.
    struct Host(Option<Entity<PreviewImage>>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().size(px(64.0)).children(self.0.clone())
        }
    }

    fn frame(seed: u8) -> Arc<RenderImage> {
        render_image(ImageFrame {
            frame_id: u64::from(seed),
            width: 4,
            height: 2,
            pixels: vec![seed; 4 * 2 * 4],
        })
        .unwrap()
    }

    /// #3160's VM soak: each open of the player kept its last frame (about
    /// 6 MB). Frames swapped, cleared and held at the layer's drop, all from
    /// inside the window's update as the player's close runs, leave the
    /// atlas.
    #[gpui::test]
    fn a_closed_or_dropped_image_layer_keeps_no_frame_in_the_atlas(cx: &mut gpui::TestAppContext) {
        let (host, window) =
            cx.add_window_view(|_, cx| Host(Some(cx.new(|cx| PreviewImage::new(4.0, cx)))));
        let layer = window.update(|_, cx| host.read(cx).0.clone().unwrap());
        let show = |frame: Option<Arc<RenderImage>>, window: &mut gpui::VisualTestContext| {
            window.update(|_, cx| layer.update(cx, |layer, cx| layer.show(frame, cx)));
            window.run_until_parked();
        };
        let mut shown = Vec::new();
        for cycle in 0..5_u8 {
            for step in 0..3_u8 {
                let next = frame(cycle * 3 + step + 1);
                show(Some(next.clone()), window);
                assert!(window.update(|window, _| window.has_image_atlas_entry(&next)));
                shown.push(next);
            }
            // Close: the held frame goes.
            show(None, window);
        }
        let kept = |window: &mut gpui::VisualTestContext, frames: &[Arc<RenderImage>]| {
            window.update(|window, _| {
                frames
                    .iter()
                    .filter(|frame| window.has_image_atlas_entry(frame))
                    .count()
            })
        };
        assert_eq!(
            kept(window, &shown),
            0,
            "frames kept after 5 open/close cycles"
        );
        // Dropped while it still holds a frame (a player released open).
        // The last handle goes inside an update, as the player's does: GPUI
        // releases a dropped entity (and runs its `on_release`) when that
        // update's effects flush, never on a bare drop outside one.
        let last = frame(200);
        show(Some(last.clone()), window);
        assert_eq!(kept(window, std::slice::from_ref(&last)), 1);
        host.update(window, |host, cx| {
            host.0 = None;
            drop(layer);
            cx.notify();
        });
        window.run_until_parked();
        assert_eq!(
            kept(window, std::slice::from_ref(&last)),
            0,
            "the dropped layer's frame"
        );
    }

    #[test]
    fn a_tight_bgra_frame_makes_an_image_and_a_short_one_does_not() {
        let frame = |pixels: usize| ImageFrame {
            frame_id: 7,
            width: 4,
            height: 2,
            pixels: vec![0x80; pixels],
        };
        assert!(render_image(frame(4 * 2 * 4)).is_some());
        assert!(render_image(frame(4 * 2 * 4 - 1)).is_none());
    }

    /// Replicates the player's slot (`session_player/native.rs`: `w_full()`
    /// inside a fixed-width host, `h(slot_height)`, `overflow_hidden()`) and
    /// Studio's matching-aspect slot.
    struct SlotHost {
        width: f32,
        height: f32,
        image: Entity<PreviewImage>,
    }

    impl Render for SlotHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(
                div()
                    .relative()
                    .w_full()
                    .h(px(self.height))
                    .overflow_hidden()
                    .child(self.image.clone()),
            )
        }
    }

    fn sized_frame(width: u32, height: u32) -> Arc<RenderImage> {
        render_image(ImageFrame {
            frame_id: 1,
            width,
            height,
            pixels: vec![0x80; (width * height * 4) as usize],
        })
        .unwrap()
    }

    /// Issue #3322: in a slot whose aspect differs from the frame (such as
    /// the in-app player's 728x300 slot), `PreviewImage` must lay out inside
    /// the slot so `ObjectFit::Contain` shows the whole frame centered with
    /// side or top/bottom bars, never overflowing the slot height to crop the
    /// bottom. Matching-aspect Studio slots must remain unchanged.
    #[gpui::test]
    fn preview_image_contains_all_aspect_ratios_within_wide_and_narrow_slots(
        cx: &mut gpui::TestAppContext,
    ) {
        let slots = [
            ("wide-player", 728.0_f32, 300.0_f32, 6.0_f32),
            ("narrow-slot", 300.0_f32, 500.0_f32, 6.0_f32),
            ("studio-16x9", 640.0_f32, 360.0_f32, 0.0_f32),
            ("studio-9x16", 360.0_f32, 640.0_f32, 0.0_f32),
        ];
        let frames = [
            ("16:9", 160_u32, 90_u32),
            ("9:16", 90_u32, 160_u32),
            ("4:3", 160_u32, 120_u32),
            ("21:9", 252_u32, 108_u32),
            ("32:9", 320_u32, 90_u32),
        ];

        for (slot_name, slot_w, slot_h, radius) in slots {
            let (host, window) = cx.add_window_view(|_, cx| SlotHost {
                width: slot_w,
                height: slot_h,
                image: cx.new(|cx| PreviewImage::new(radius, cx)),
            });
            window.update(|window, _| window.resize(size(px(800.0), px(700.0))));
            let layer = window.update(|_, cx| host.read(cx).image.clone());

            for (frame_name, fw, fh) in frames {
                let pic = sized_frame(fw, fh);
                window.update(|_, cx| {
                    layer.update(cx, |layer, cx| layer.show(Some(pic.clone()), cx))
                });
                window.run_until_parked();

                let elem = window
                    .debug_bounds("preview-image-frame")
                    .unwrap_or_else(|| {
                        panic!("{slot_name} / {frame_name}: preview-image-frame not laid out")
                    });
                let elem_w = f32::from(elem.size.width);
                let elem_h = f32::from(elem.size.height);
                assert!(
                    (elem_w - slot_w).abs() <= 0.5 && (elem_h - slot_h).abs() <= 0.5,
                    "{slot_name} ({slot_w}x{slot_h}) / {frame_name} ({fw}x{fh}): \
                     element laid out to {elem_w:.2}x{elem_h:.2}, overflowing slot"
                );

                let painted = window
                    .update(|_, cx| layer.read(cx).painted.get())
                    .unwrap_or_else(|| {
                        panic!("{slot_name} / {frame_name}: paint_image did not run")
                    });
                assert_eq!(
                    painted,
                    ObjectFit::Contain.get_bounds(elem, pic.size(0)),
                    "{slot_name} / {frame_name}: painted bounds diverged from contain fit"
                );
                let px_x = f32::from(painted.origin.x - elem.origin.x);
                let px_y = f32::from(painted.origin.y - elem.origin.y);
                let px_w = f32::from(painted.size.width);
                let px_h = f32::from(painted.size.height);

                let frame_aspect = fw as f32 / fh as f32;
                let slot_aspect = slot_w / slot_h;
                let (exp_w, exp_h) = if slot_aspect > frame_aspect {
                    (slot_h * frame_aspect, slot_h)
                } else {
                    (slot_w, slot_w / frame_aspect)
                };
                let exp_x = (slot_w - exp_w) / 2.0;
                let exp_y = (slot_h - exp_h) / 2.0;

                assert!(
                    (px_x - exp_x).abs() <= 0.5
                        && (px_y - exp_y).abs() <= 0.5
                        && (px_w - exp_w).abs() <= 0.5
                        && (px_h - exp_h).abs() <= 0.5,
                    "{slot_name} / {frame_name}: painted ({px_x:.2}, {px_y:.2}, {px_w:.2}x{px_h:.2}), \
                     expected ({exp_x:.2}, {exp_y:.2}, {exp_w:.2}x{exp_h:.2})"
                );
                assert!(
                    px_x >= -0.5
                        && px_y >= -0.5
                        && px_x + px_w <= slot_w + 0.5
                        && px_y + px_h <= slot_h + 0.5,
                    "{slot_name} / {frame_name}: painted rect escapes slot bounds"
                );
            }
            window.update(|_, cx| layer.update(cx, |layer, cx| layer.show(None, cx)));
            window.run_until_parked();
        }
    }
}

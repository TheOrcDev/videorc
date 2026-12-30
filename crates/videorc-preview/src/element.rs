//! The preview element: the layer on the UI thread, the feed on the runtime,
//! and the contracts' watchdog between them.
//!
//! The UI owns a [`PreviewElement`] on its thread: it attaches the layer
//! once the native window exists, places it on the placeholder's rect in
//! the same layout pass, and carries out the two orders the watchdog can
//! only ask the UI thread for (re-place the layer, rebuild the native
//! path). The feed ([`crate::feed`]) runs on the tokio runtime. The
//! watchdog ticks every 750 ms (`FIRST_FRAME_TICK_MS`), builds a
//! [`first_frame::Snapshot`] from the feed's telemetry, runs the first-frame
//! contract until it is met and the presenting watch from then on, executes
//! the healing ladder, and publishes a [`PreviewStatus`] whenever it changes:
//! to the UI (through `notify`), to the log, and on a `watch` channel. A
//! fallback or a stall is a named state with its reason, never a silent
//! placeholder (AGENTS.md "Native Preview Rules").
//!
//! S2.3c: the element has two [`Route`]s. The layer route (the default) is
//! the `CAMetalLayer`; the texture route hands each frame to the UI as a
//! wgpu texture (`feed::TextureSink`) so the UI framework draws it itself
//! and can draw over it (the scene editor's handles). A switch is a
//! [`Handover`]: both sinks run until the new one has shown two frames (so
//! its first is on screen), then the old one stops; the layer hides or
//! shows in that same step. No frame is blank or stale on the way.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use raw_window_handle::HasWindowHandle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use videorc_app_core::client::socket::ENGINE_NOT_CONNECTED;
use videorc_app_core::supervisor::BackendState;
use videorc_app_core::{Level, Logger};
use videorc_protocol::PreviewSurfaceBounds;

use crate::LayerRect;
use crate::bounds::{Canvas, WindowGeometry, surface_bounds};
use crate::feed::{Feed, FeedCommand, FeedConfig, FeedReport, Telemetry, TextureSink};
use crate::first_frame::{
    self, Assessment, Budgets, HealingAction, Ledger, Presenting, PresentingWatch,
    PresentingWatchBudgets, Snapshot,
};
#[cfg(not(target_os = "macos"))]
use crate::gpui_image;
#[cfg(target_os = "linux")]
use crate::linux::{NativeHost, Placement, Presenter as LinuxPresenter};
#[cfg(target_os = "macos")]
use crate::macos::{Presenter, VideoLayer};

/// `FIRST_FRAME_TICK_MS`.
pub const TICK: Duration = Duration::from_millis(750);

/// S3.1b: the status's reason while the smokes' suspend holds the surface
/// down (`suspend-native-preview-surface`).
pub const SUSPENDED_REASON: &str = "The preview surface is suspended (smoke harness).";

/// The status's reason while a closed Preview holds the surface down
/// ([`PreviewElement::park`]).
pub const PARKED_REASON: &str = "The Preview is closed: no surface until it opens.";

/// How long no Preview may be on screen before the feed rests
/// ([`PreviewElement::rest`]): a page flip and back inside it never stops
/// the feed.
pub const REST_AFTER: Duration = Duration::from_secs(1);

/// Rests the feed once no Preview has been on screen for [`REST_AFTER`]:
/// the host says its pages are away ([`PreviewElement::rest`]), or (Wayland)
/// the compositor stopped showing the child (the presenter's frame-callback
/// probe). Back at once when either shows again. Any change during the hold
/// starts the decision again.
async fn rest_controller(
    mut host_away: watch::Receiver<bool>,
    mut occluded: watch::Receiver<bool>,
    feed: tokio::sync::mpsc::UnboundedSender<FeedCommand>,
    logger: Logger,
) {
    let mut resting = false;
    let mut was_occluded = false;
    loop {
        let away = *host_away.borrow_and_update();
        let hidden = *occluded.borrow_and_update();
        let uncovered = was_occluded && !hidden && !away;
        was_occluded = hidden;
        let want = away || hidden;
        if want && !resting {
            tokio::select! {
                _ = tokio::time::sleep(REST_AFTER) => {
                    resting = true;
                    logger.log(
                        Level::Info,
                        &format!(
                            "[preview] no Preview on screen for {} ms ({}): the feed rests",
                            REST_AFTER.as_millis(),
                            if away { "its page is away" } else { "the compositor stopped showing it" }
                        ),
                    );
                    if feed.send(FeedCommand::Rest(true)).is_err() {
                        return;
                    }
                }
                changed = host_away.changed() => if changed.is_err() { return },
                changed = occluded.changed() => if changed.is_err() { return },
            }
            continue;
        }
        if !want && resting {
            resting = false;
            logger.log(
                Level::Info,
                "[preview] a Preview is visible again; resuming the feed",
            );
            if feed.send(FeedCommand::Rest(false)).is_err() {
                return;
            }
        }
        if uncovered && feed.send(FeedCommand::Kick).is_err() {
            return;
        }
        tokio::select! {
            changed = host_away.changed() => if changed.is_err() { return },
            changed = occluded.changed() => if changed.is_err() { return },
        }
    }
}

/// S2.3c: a route handover that has not settled by then settles anyway, with
/// a warning (the new sink shows nothing, so the old one must not hold on).
pub const HANDOVER_TIMEOUT: Duration = Duration::from_millis(1500);
/// S2.3c: the new sink must have drawn this many frames before the old one
/// stops: the first is on screen once the second is drawn.
pub const HANDOVER_FRAMES: u64 = 2;

/// S2.3c: how the preview reaches the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The `CAMetalLayer` presented by the element's own thread (D1's
    /// default; the UI draws nothing per frame).
    Layer,
    /// The UI draws the imported texture itself, so it can draw over the
    /// video (the scene editor); costs CPU per frame while it is on.
    Texture,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::Layer => "layer",
            Route::Texture => "texture",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "layer" => Some(Route::Layer),
            "texture" => Some(Route::Texture),
            _ => None,
        }
    }
}

/// S2.3c: a route switch in flight; both sinks show frames until it settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handover {
    /// Towards the texture route: the layer keeps presenting until the UI has
    /// drawn `drawn` texture frames.
    ToTexture { started_at: Instant, drawn: u64 },
    /// Towards the layer route: the layer presents hidden until it has
    /// committed frames past `layer_presented_before`, then shows.
    ToLayer {
        started_at: Instant,
        layer_presented_before: u64,
    },
}

impl Handover {
    pub fn target(self) -> Route {
        match self {
            Handover::ToTexture { .. } => Route::Texture,
            Handover::ToLayer { .. } => Route::Layer,
        }
    }

    fn started_at(self) -> Instant {
        match self {
            Handover::ToTexture { started_at, .. } | Handover::ToLayer { started_at, .. } => {
                started_at
            }
        }
    }
}

/// Whether the layer is on screen for this route and handover: the settled
/// layer route, or the switch towards the texture route (the layer stays
/// until the texture has drawn).
pub fn layer_shown(route: Route, handover: Option<Handover>) -> bool {
    matches!(
        (route, handover),
        (Route::Layer, None) | (_, Some(Handover::ToTexture { .. }))
    )
}

/// Whether the presenter draws into the layer: whenever the layer is shown,
/// plus the switch towards it (it presents hidden until its first frames).
pub fn layer_presents(route: Route, handover: Option<Handover>) -> bool {
    layer_shown(route, handover) || matches!(handover, Some(Handover::ToLayer { .. }))
}

/// Whether the texture sink is on: the texture route (settled or not) and
/// the switch away from it.
pub fn texture_showing(route: Route, handover: Option<Handover>) -> bool {
    route == Route::Texture || matches!(handover, Some(Handover::ToLayer { .. }))
}

/// What the watchdog asks the UI thread to do.
#[derive(Debug, Clone, PartialEq)]
pub enum UiRequest {
    /// The status changed; show its hint.
    Status(PreviewStatus),
    /// Reapply placement and send any bounds invalidated by the watchdog.
    Kick,
    /// `reset-native-path`: rebuild the presenter and the layer
    /// ([`PreviewElement::reset_native_path`]).
    ResetNativePath,
}

/// Where the preview is, for people.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No backend connection yet, or it dropped.
    Disconnected,
    /// The first-frame contract is pending.
    Starting,
    /// The program is visible and advancing.
    Presenting,
    /// A healing action is running.
    Healing,
    /// The presenting watch exhausted its ladder; the watch goes on.
    Stalled,
    /// The first-frame contract failed within its budget.
    Fallback,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Disconnected => "disconnected",
            Phase::Starting => "starting",
            Phase::Presenting => "presenting",
            Phase::Healing => "healing",
            Phase::Stalled => "stalled",
            Phase::Fallback => "fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewStatus {
    pub phase: Phase,
    /// The truthful reason (`first_frame::blocked_reason`), or the error:
    /// the log's and `preview-window-state`'s, never a slot's (S3.0h).
    pub reason: Option<String>,
    pub presented_frame_id: u64,
    pub present_fps: Option<f64>,
    pub frame_width: u32,
    pub frame_height: u32,
}

impl PreviewStatus {
    pub fn initial() -> Self {
        Self {
            phase: Phase::Disconnected,
            reason: Some(ENGINE_NOT_CONNECTED.to_string()),
            presented_frame_id: 0,
            present_fps: None,
            frame_width: 0,
            frame_height: 0,
        }
    }

    /// One line for the log. The slots never show the reason: they say
    /// the phase in the renderer's words ([`crate::words`], S3.0h).
    pub fn describe(&self) -> String {
        let mut text = self.phase.as_str().to_string();
        if let Some(reason) = &self.reason {
            text.push_str(": ");
            text.push_str(reason);
        }
        if self.phase == Phase::Presenting {
            text.push_str(&format!(
                " ({}x{}, frame {}{})",
                self.frame_width,
                self.frame_height,
                self.presented_frame_id,
                self.present_fps
                    .map(|fps| format!(", {fps:.1} fps"))
                    .unwrap_or_default()
            ));
        }
        text
    }
}

/// How the element is set up.
pub struct ElementConfig {
    pub feed: FeedConfig,
    pub canvas: Canvas,
    /// The slot's corner radius in points, for the surface's record.
    pub corner_radius: f64,
    /// Delivers the watchdog's requests to the UI thread.
    pub notify: Arc<dyn Fn(UiRequest) + Send + Sync>,
    /// S2.3c: the texture route's sink, when the UI has a wgpu device to
    /// import into; without one the texture route is refused by name.
    pub texture: Option<TextureSink>,
    pub logger: Logger,
}

/// The native half: the Metal presenter and the CAMetalLayer on macOS; the
/// Linux presenter (plan 220 S4.2c: a `wl_subsurface` or an X11 child
/// window over the CPU ring, `crate::linux`); nothing yet on Windows (plan
/// 220 S4.1d: the CPU route draws through the texture sink; S4.1c adds the
/// Windows presenter).
#[cfg(target_os = "macos")]
struct Native {
    presenter: Option<Presenter>,
    layer: Option<VideoLayer>,
}

/// Linux: the presenter exists from `attach` on (it is the child of one
/// host window); `presents` is what the feed was last told. Where the
/// window system takes no child, the host moves the element onto GPUI's
/// image instead (plan 260 P143, [`PreviewElement::attach_image`]), as on
/// Windows.
#[cfg(target_os = "linux")]
struct Native {
    presenter: Option<LinuxPresenter>,
    /// Plan 260 S2.3c: where the next attach puts the child.
    stacking: crate::linux::Stacking,
    /// P143: GPUI's image, the CPU route without a child.
    image: ImageNative,
    /// The frames go to `image`, not to a child.
    on_image: bool,
}

/// Windows (route (d)): the presenter is a one-frame mailbox the UI paints
/// as a GPUI image (`gpui_image`). It exists from `start` on, hidden and
/// unplaced, so the UI can give it its waker before the first frame; the
/// same presenter serves the docked slot and the floating window. Linux
/// uses it where the window system takes no child (P143).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
type Native = ImageNative;

#[cfg(not(target_os = "macos"))]
struct ImageNative {
    presenter: gpui_image::Presenter,
    /// `attach`ed: the layer route presents into the presenter.
    attached: bool,
    /// The window's scale, for the drawable size in device pixels.
    scale: f64,
}

#[cfg(target_os = "macos")]
impl Native {
    fn start() -> Result<Self, String> {
        let presenter = Presenter::start().map_err(|error| format!("Metal presenter: {error}"))?;
        Ok(Self {
            presenter: Some(presenter),
            layer: None,
        })
    }

    fn client(&self) -> Option<crate::macos::PresenterClient> {
        self.presenter.as_ref().map(Presenter::client)
    }

    fn has_layer(&self) -> bool {
        self.layer.is_some()
    }

    fn set_frame(&mut self, rect: LayerRect, _geometry: &WindowGeometry) -> bool {
        match self.layer.as_mut() {
            Some(layer) => layer.set_frame(rect),
            None => false,
        }
    }

    fn set_hidden(&mut self, hidden: bool) {
        if let Some(layer) = self.layer.as_mut() {
            layer.set_hidden(hidden);
        }
    }

    fn reapply_frame(&mut self) {
        if let Some(layer) = self.layer.as_mut() {
            layer.reapply_frame();
        }
    }

    fn drawable(&self) -> Option<((f64, f64), f64)> {
        self.layer
            .as_ref()
            .map(|layer| (layer.drawable_size(), layer.scale()))
    }

    fn frame(&self) -> Option<LayerRect> {
        self.layer.as_ref().and_then(VideoLayer::frame)
    }

    fn displayed_frame(&self) -> Option<LayerRect> {
        self.layer.as_ref().and_then(VideoLayer::displayed_frame)
    }

    fn display_max_fps(&self) -> Option<u32> {
        self.layer.as_ref().and_then(Presenter::display_max_fps)
    }

    fn screen_height(&self) -> Option<f64> {
        self.layer.as_ref().and_then(VideoLayer::screen_height)
    }

    /// Tells the presenter which layer to draw into.
    fn present_into_layer(&self, presents: bool) {
        if let Some(presenter) = &self.presenter {
            match (&self.layer, presents) {
                (Some(layer), true) => presenter.add_layer(0, layer),
                _ => presenter.remove_layer(0),
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Native {
    fn start() -> Result<Self, String> {
        Ok(Self {
            presenter: None,
            stacking: crate::linux::Stacking::default(),
            image: ImageNative::start()?,
            on_image: false,
        })
    }

    fn client(&self) -> Option<crate::CpuPresenterClient> {
        if self.on_image {
            return self.image.client().map(crate::CpuPresenterClient::Image);
        }
        self.presenter
            .as_ref()
            .map(|presenter| crate::CpuPresenterClient::Child(presenter.client()))
    }

    fn has_layer(&self) -> bool {
        if self.on_image {
            return self.image.has_layer();
        }
        self.presenter.is_some()
    }

    /// The child follows the slot: logical points, and the window's scale
    /// for the X11 child (device pixels).
    fn set_frame(&mut self, rect: LayerRect, geometry: &WindowGeometry) -> bool {
        if self.on_image {
            return self.image.set_frame(rect, geometry);
        }
        match self.presenter.as_mut() {
            Some(presenter) => presenter.set_placement(Placement {
                rect,
                scale: geometry.scale_factor,
            }),
            None => false,
        }
    }

    fn is_hidden(&self) -> bool {
        if self.on_image {
            return self.image.presenter.hidden();
        }
        self.presenter
            .as_ref()
            .is_some_and(LinuxPresenter::is_hidden)
    }

    fn set_hidden(&mut self, hidden: bool) {
        if self.on_image {
            self.image.set_hidden(hidden);
            return;
        }
        if let Some(presenter) = self.presenter.as_mut() {
            presenter.set_hidden(hidden);
        }
    }

    fn reapply_frame(&mut self) {
        if self.on_image {
            self.image.reapply_frame();
            return;
        }
        if let Some(presenter) = self.presenter.as_ref() {
            presenter.reapply_placement();
        }
    }

    /// The child's size in device pixels, and the scale.
    fn drawable(&self) -> Option<((f64, f64), f64)> {
        if self.on_image {
            return self.image.drawable();
        }
        let placement = self.presenter.as_ref()?.placement()?;
        Some((
            (
                placement.rect.width * placement.scale,
                placement.rect.height * placement.scale,
            ),
            placement.scale,
        ))
    }

    fn frame(&self) -> Option<LayerRect> {
        if self.on_image {
            return self.image.frame();
        }
        Some(self.presenter.as_ref()?.placement()?.rect)
    }

    fn displayed_frame(&self) -> Option<LayerRect> {
        self.frame()
    }

    fn display_max_fps(&self) -> Option<u32> {
        None
    }

    fn screen_height(&self) -> Option<f64> {
        None
    }

    /// The feed is told through `apply_sinks` (the presenter's client goes
    /// with the CPU ring's reader); nothing to do on the native half.
    fn present_into_layer(&self, _presents: bool) {}

    /// What the surface's status names, once attached.
    fn backing(&self) -> Option<crate::linux::Backing> {
        self.presenter.as_ref().map(LinuxPresenter::backing)
    }
}

// Linux's `Native` answers the rest itself.
#[cfg(not(target_os = "macos"))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
impl ImageNative {
    fn start() -> Result<Self, String> {
        Ok(Self {
            presenter: gpui_image::Presenter::start(),
            attached: false,
            scale: 1.0,
        })
    }

    fn client(&self) -> Option<gpui_image::PresenterClient> {
        self.attached.then(|| self.presenter.client())
    }

    fn has_layer(&self) -> bool {
        self.attached
    }

    /// The image follows the slot, in logical points (GPUI paints it).
    fn set_frame(&mut self, rect: LayerRect, geometry: &WindowGeometry) -> bool {
        if !self.attached {
            return false;
        }
        self.scale = geometry.scale_factor;
        self.presenter.set_placement(rect)
    }

    fn set_hidden(&mut self, hidden: bool) {
        self.presenter.set_hidden(hidden);
    }

    fn reapply_frame(&mut self) {
        if self.attached {
            self.presenter.repaint();
        }
    }

    /// The slot's size in device pixels, and the scale.
    fn drawable(&self) -> Option<((f64, f64), f64)> {
        let rect = self.frame()?;
        Some((
            (rect.width * self.scale, rect.height * self.scale),
            self.scale,
        ))
    }

    fn frame(&self) -> Option<LayerRect> {
        self.attached.then(|| self.presenter.placement()).flatten()
    }

    fn displayed_frame(&self) -> Option<LayerRect> {
        self.frame()
    }

    fn display_max_fps(&self) -> Option<u32> {
        None
    }

    fn screen_height(&self) -> Option<f64> {
        None
    }

    /// The feed is told through `apply_sinks` (the presenter's client goes
    /// with the CPU ring's reader); nothing to do here.
    fn present_into_layer(&self, _presents: bool) {}

    fn backing(&self) -> gpui_image::Backing {
        self.presenter.backing()
    }
}

/// The element, owned by the UI thread.
pub struct PreviewElement {
    handle: tokio::runtime::Handle,
    feed: Option<Feed>,
    native: Native,
    rect: Option<LayerRect>,
    geometry: Option<WindowGeometry>,
    canvas: Canvas,
    corner_radius: f64,
    /// The host's visibility decision (S2.3b: a docked preview hides on
    /// purpose behind a dialog; the reason is the host's to report).
    visible: bool,
    /// The host keeps its own words over the picture (a failure card): the
    /// layer hides, but unlike `visible` the surface stays visible and the
    /// watchdog keeps judging (a hidden layer still presents), so recovery
    /// and Retry go on.
    covered: bool,
    /// The bounds last handed to the feed (the status reports them).
    last_bounds: Option<PlacedBounds>,
    /// Resend the current bounds after a feed or presenter lifecycle change.
    bounds_invalidated: Arc<AtomicBool>,
    /// S2.3c: the route asked for, the switch in flight, and the sink.
    route: Route,
    handover: Option<Handover>,
    texture: Option<TextureSink>,
    watchdog: Option<JoinHandle<()>>,
    status: watch::Receiver<PreviewStatus>,
    /// Retry preview's count: the watchdog starts the first-frame contract
    /// again, with a fresh budget, whenever it moves.
    rearm: Arc<AtomicU64>,
    /// [`Self::rest`]'s say (no Preview on screen), the presenter's (the
    /// compositor stopped showing the child) and the task that rests the
    /// feed on either ([`rest_controller`]).
    host_away: watch::Sender<bool>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    occluded: watch::Sender<bool>,
    rest: Option<JoinHandle<()>>,
    logger: Logger,
}

impl PreviewElement {
    /// Starts the presenter, the feed and the watchdog. Fails when Metal is
    /// unavailable: the caller shows that reason (never a silent downgrade).
    /// Off macOS there is no presenter: the element starts on the texture
    /// route and needs its sink, or refuses by name.
    pub fn start(
        handle: &tokio::runtime::Handle,
        state: watch::Receiver<BackendState>,
        config: ElementConfig,
    ) -> Result<Self, String> {
        let native = Native::start()?;
        #[cfg(target_os = "macos")]
        let feed = Feed::start(handle, state, config.feed, native.client());
        #[cfg(not(target_os = "macos"))]
        let feed = Feed::start(handle, state, config.feed);
        // S4.2c: Linux starts on the layer route too (the presenter comes
        // with the first `attach`); the host falls back to the texture
        // route, by name, when no window system takes a child. Windows
        // (route (d)) presents into its GPUI image from the first attach.
        let route = Route::Layer;
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let rearm = Arc::new(AtomicU64::new(0));
        let bounds_invalidated = Arc::new(AtomicBool::new(false));
        let (host_away, host_away_rx) = watch::channel(false);
        let (occluded, occluded_rx) = watch::channel(false);
        let rest = handle.spawn(rest_controller(
            host_away_rx,
            occluded_rx,
            feed.sender(),
            config.logger.clone(),
        ));
        let watchdog = handle.spawn(watchdog(
            feed.telemetry_handle(),
            feed.sender(),
            config.notify,
            config.logger.clone(),
            status_tx,
            rearm.clone(),
            bounds_invalidated.clone(),
        ));
        let mut element = Self {
            handle: handle.clone(),
            feed: Some(feed),
            native,
            rect: None,
            geometry: None,
            canvas: config.canvas,
            corner_radius: config.corner_radius,
            visible: true,
            covered: false,
            last_bounds: None,
            bounds_invalidated,
            route,
            handover: None,
            texture: config.texture,
            watchdog: Some(watchdog),
            status,
            rearm,
            host_away,
            occluded,
            rest: Some(rest),
            logger: config.logger,
        };
        if route == Route::Texture {
            // The sink is on from the first frame (no layer to hand over from).
            element.apply_sinks();
        }
        Ok(element)
    }

    // --- S2.3c: the routes ---

    /// The route asked for (the target while a handover is in flight).
    pub fn route(&self) -> Route {
        self.route
    }

    pub fn handover(&self) -> Option<Handover> {
        self.handover
    }

    /// Whether the UI should draw the texture (and keep the Image bound).
    pub fn texture_showing(&self) -> bool {
        texture_showing(self.route, self.handover)
    }

    /// Whether the layer is on screen right now.
    pub fn layer_shown(&self) -> bool {
        layer_shown(self.route, self.handover)
    }

    /// Whether the texture route can be used at all.
    pub fn texture_route_available(&self) -> bool {
        self.texture.is_some()
    }

    /// Switches the route. Towards the texture route: the texture sink
    /// starts and the layer keeps presenting until [`texture_frame_drawn`]
    /// (Self::texture_frame_drawn) has counted `HANDOVER_FRAMES`. Towards the
    /// layer route: the presenter draws into the hidden layer until it has
    /// committed `HANDOVER_FRAMES`, then the layer shows and the texture sink
    /// stops ([`tick_handover`](Self::tick_handover) watches for that).
    /// A switch during a handover reverses it on the spot. Refuses the
    /// texture route when no device was given.
    pub fn set_route(&mut self, route: Route) -> Result<(), String> {
        if route == Route::Texture && self.texture.is_none() {
            return Err("the texture route has no wgpu device to import into".to_string());
        }
        if self.route == route {
            return Ok(());
        }
        let now = Instant::now();
        let previous = self.route;
        self.route = route;
        match (route, self.handover) {
            (Route::Texture, None) => {
                if let (Some(feed), Some(sink)) = (&self.feed, &self.texture) {
                    feed.send(FeedCommand::TextureSink(Some(sink.clone())));
                }
                self.handover = Some(Handover::ToTexture {
                    started_at: now,
                    drawn: 0,
                });
            }
            (Route::Texture, Some(Handover::ToLayer { .. })) => {
                // Reversed before the layer showed: the texture sink is still
                // on; the layer stops again.
                self.handover = None;
                self.apply_sinks();
            }
            (Route::Layer, None) => {
                self.handover = Some(Handover::ToLayer {
                    started_at: now,
                    layer_presented_before: self.telemetry().layer_presented,
                });
                self.apply_sinks();
            }
            (Route::Layer, Some(Handover::ToTexture { .. })) => {
                // Reversed before the layer hid: the layer never stopped; the
                // texture sink goes.
                self.handover = None;
                if let Some(feed) = &self.feed {
                    feed.send(FeedCommand::TextureSink(None));
                }
            }
            (Route::Texture, Some(Handover::ToTexture { .. }))
            | (Route::Layer, Some(Handover::ToLayer { .. })) => {}
        }
        self.apply_layer_hidden();
        self.logger.log(
            Level::Info,
            &format!(
                "[preview] route: {} -> {} ({})",
                previous.as_str(),
                route.as_str(),
                match self.handover {
                    Some(_) => "handover started, both routes show until the new one has drawn",
                    None => "settled",
                }
            ),
        );
        Ok(())
    }

    /// The UI drew a frame with a texture bound (its rendering notifier's
    /// `AfterRendering`, or the next bind when there is none). Settles a
    /// handover towards the texture route after `HANDOVER_FRAMES`. Returns
    /// true when the handover settled on this call.
    pub fn texture_frame_drawn(&mut self) -> bool {
        let Some(Handover::ToTexture { started_at, drawn }) = self.handover else {
            return false;
        };
        let drawn = drawn + 1;
        if drawn < HANDOVER_FRAMES {
            self.handover = Some(Handover::ToTexture { started_at, drawn });
            return false;
        }
        self.settle(&format!(
            "the texture route drew {drawn} frames in {:.0} ms; the layer hides",
            started_at.elapsed().as_secs_f64() * 1000.0
        ));
        true
    }

    /// Watches a handover towards the layer route (the layer's commits) and
    /// the timeout of either. Returns true when the handover settled on this
    /// call.
    pub fn tick_handover(&mut self) -> bool {
        let Some(handover) = self.handover else {
            return false;
        };
        if let Handover::ToLayer {
            started_at,
            layer_presented_before,
        } = handover
        {
            let committed = self
                .telemetry()
                .layer_presented
                .saturating_sub(layer_presented_before);
            if committed >= HANDOVER_FRAMES {
                self.settle(&format!(
                    "the layer committed {committed} frames in {:.0} ms; it shows and the texture route stops",
                    started_at.elapsed().as_secs_f64() * 1000.0
                ));
                return true;
            }
        }
        if handover.started_at().elapsed() >= HANDOVER_TIMEOUT {
            self.logger.log(
                Level::Warn,
                &format!(
                    "[preview] route handover to {} did not settle within {HANDOVER_TIMEOUT:?}: settling anyway",
                    handover.target().as_str()
                ),
            );
            self.settle("timed out");
            return true;
        }
        false
    }

    /// Ends the handover: the sinks and the layer's visibility follow the
    /// settled route.
    fn settle(&mut self, why: &str) {
        self.handover = None;
        self.apply_sinks();
        self.apply_layer_hidden();
        self.logger.log(
            Level::Info,
            &format!("[preview] route: {} settled: {why}", self.route.as_str()),
        );
    }

    /// Tells the feed which sinks are on for the current route and handover,
    /// and the presenter which layer to draw into.
    fn apply_sinks(&mut self) {
        let presents = layer_presents(self.route, self.handover);
        let texture = texture_showing(self.route, self.handover);
        self.native.present_into_layer(presents);
        if let Some(feed) = &self.feed {
            #[cfg(target_os = "macos")]
            feed.send(FeedCommand::Presenter(
                presents.then(|| self.native.client()).flatten(),
            ));
            #[cfg(not(target_os = "macos"))]
            feed.send(FeedCommand::CpuPresenter(
                presents.then(|| self.native.client()).flatten(),
            ));
            feed.send(FeedCommand::TextureSink(
                texture.then(|| self.texture.clone()).flatten(),
            ));
        }
    }

    /// The layer's hidden flag: the host's decision and the route's.
    /// Whether the layer shows: the host shows it, nothing of the host's
    /// covers it, and the route puts it on screen.
    fn layer_on_screen(&self) -> bool {
        self.visible && !self.covered && layer_shown(self.route, self.handover)
    }

    fn apply_layer_hidden(&mut self) {
        let shown = self.layer_on_screen();
        #[cfg(target_os = "linux")]
        let was_hidden = self.native.is_hidden();
        self.native.set_hidden(!shown);
        #[cfg(target_os = "linux")]
        if was_hidden
            && shown
            && let Some(feed) = &self.feed
        {
            // Replace the held picture with the latest ring frame at once.
            feed.send(FeedCommand::Kick);
        }
    }

    /// Adds the layer to the window (main thread, after the native window
    /// exists) and places it on the rect given so far. A layer in another
    /// window is removed first: the element has one layer, in one host, and
    /// moving it between windows never touches the backend's surface
    /// (S2.3b's dock and undock).
    #[cfg(target_os = "macos")]
    pub fn attach(&mut self, window: &dyn HasWindowHandle) -> Result<(), String> {
        let presenter = self
            .native
            .presenter
            .as_ref()
            .ok_or_else(|| "the presenter is down".to_string())?;
        self.native.layer = None;
        let mut layer = VideoLayer::attach(window, presenter.device())?;
        layer.set_hidden(!self.layer_on_screen());
        let presents = layer_presents(self.route, self.handover);
        if presents {
            presenter.add_layer(0, &layer);
        }
        self.native.layer = Some(layer);
        if let (Some(rect), Some(geometry)) = (self.rect, self.geometry) {
            self.place(rect, geometry);
        }
        // The new layer starts empty, and a Preview-only run on a static
        // scene skips ticks until the 1 s heartbeat (plan 261 S2): present
        // the latest held frame into it now.
        if presents && let Some(feed) = &self.feed {
            feed.send(FeedCommand::Kick);
        }
        Ok(())
    }

    /// Wayland positions take effect on the parent window's next commit.
    #[cfg(target_os = "linux")]
    pub fn watch_wayland_parent_redraw(&self, tx: tokio::sync::mpsc::Sender<()>) {
        if let Some(presenter) = &self.native.presenter {
            presenter.watch_parent_redraw(tx);
        }
    }

    /// Plan 220 S4.2c, Linux: builds the presenter's child in `window` (a
    /// subsurface under Wayland, a child window under X11) and places it on
    /// the rect given so far; a child in another window goes first. The
    /// feed's CPU reader gets the presenter when the layer route presents.
    /// A window system that takes no child is the error, by name: the host
    /// falls back to the texture route and says so.
    #[cfg(target_os = "linux")]
    pub fn attach(&mut self, window: &dyn NativeHost) -> Result<(), String> {
        self.native.presenter = None;
        self.native.on_image = false;
        self.native.image.attached = false;
        let mut presenter = LinuxPresenter::attach_with(window, self.native.stacking)?;
        presenter.set_hidden(!self.layer_on_screen());
        // A new child: shown until its own probes say otherwise.
        self.occluded.send_replace(false);
        presenter.watch_occlusion(self.occluded.clone());
        self.logger.log(
            Level::Info,
            &format!(
                "[preview] Linux presenter attached: {}, {:?} (never a native GPU surface)",
                presenter.backing().as_str(),
                presenter.stacking()
            ),
        );
        self.native.presenter = Some(presenter);
        self.bounds_invalidated.store(true, Ordering::Relaxed);
        if let (Some(rect), Some(geometry)) = (self.rect, self.geometry) {
            self.place(rect, geometry);
        }
        self.apply_sinks();
        Ok(())
    }

    /// Windows (route (d)): no window handle and no native surface. The
    /// presenter (a mailbox the UI paints as a GPUI image) presents from now
    /// on, placed on the rect given so far; docked and floating share it.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn attach(&mut self) -> Result<(), String> {
        let first = !self.native.attached;
        self.native.attached = true;
        self.native
            .set_hidden(!(self.visible && layer_shown(self.route, self.handover)));
        if first {
            self.logger.log(
                Level::Info,
                &format!(
                    "[preview] Windows presenter attached: {} (never a native surface)",
                    self.native.backing().as_str()
                ),
            );
        }
        if let (Some(rect), Some(geometry)) = (self.rect, self.geometry) {
            self.place(rect, geometry);
        }
        self.apply_sinks();
        Ok(())
    }

    /// Route (d)'s attach by one name on Windows and Linux: Windows'
    /// [`attach`](Self::attach).
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn attach_image(&mut self) -> Result<(), String> {
        self.attach()
    }

    /// Plan 260 P143, Linux without a child (the window system refused
    /// one): the frames go to GPUI's image from now on, as on Windows
    /// (route (d)), placed on the rect given so far. A child the element had
    /// goes first.
    #[cfg(target_os = "linux")]
    pub fn attach_image(&mut self) -> Result<(), String> {
        let first = !self.native.on_image;
        self.native.presenter = None;
        self.native.on_image = true;
        self.native.image.attached = true;
        self.native
            .set_hidden(!(self.visible && layer_shown(self.route, self.handover)));
        if first {
            self.logger.log(
                Level::Info,
                &format!(
                    "[preview] CPU presenter attached: {} (never a native surface)",
                    self.native.image.backing().as_str()
                ),
            );
        }
        if let (Some(rect), Some(geometry)) = (self.rect, self.geometry) {
            self.place(rect, geometry);
        }
        self.apply_sinks();
        Ok(())
    }

    /// The presenter the UI paints (its waker, its latest frame): Windows',
    /// and Linux's GPUI image (used once [`attach_image`](Self::attach_image)
    /// ran).
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn image_presenter(&self) -> &gpui_image::Presenter {
        &self.native.presenter
    }

    #[cfg(target_os = "linux")]
    pub fn image_presenter(&self) -> &gpui_image::Presenter {
        &self.native.image.presenter
    }

    /// Linux: the frames go to GPUI's image (P143), not to a child.
    #[cfg(target_os = "linux")]
    pub fn on_image(&self) -> bool {
        self.native.on_image
    }

    /// Plan 260 S2.3c (spike S0.3): where the Linux child sits against the
    /// UI's drawing. `BelowHost` lets the UI draw over the frames on Wayland,
    /// so it must leave the slot transparent; X11 stays above whatever is
    /// asked. Takes effect at the next attach or reset-native-path.
    #[cfg(target_os = "linux")]
    pub fn set_linux_stacking(&mut self, stacking: crate::linux::Stacking) {
        self.native.stacking = stacking;
    }

    /// The stacking the presenter has, once attached: what the UI paints
    /// over the slot (a transparent hole when below).
    #[cfg(target_os = "linux")]
    pub fn native_stacking(&self) -> Option<crate::linux::Stacking> {
        self.native.presenter.as_ref().map(LinuxPresenter::stacking)
    }

    /// Plan 220 S4.2c: the surface the presenter has, named for the status.
    #[cfg(target_os = "linux")]
    pub fn native_backing(&self) -> Option<crate::linux::Backing> {
        self.native.backing()
    }

    /// The Scene editor's chrome over the video can show here: Linux's
    /// Wayland subsurface (macOS draws it in GPUI over its view; X11's child
    /// window has no transparent sibling, so the Scene canvas falls back to
    /// the schematic there).
    pub fn chrome_supported(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.native
                .presenter
                .as_ref()
                .is_some_and(LinuxPresenter::chrome_supported)
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// The Scene editor's chrome over the video ([`crate::chrome`]), or none.
    /// True when it changed. Nothing off Linux (GPUI draws it itself).
    pub fn set_chrome(&mut self, scene: Option<crate::chrome::ChromeScene>) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.native
                .presenter
                .as_mut()
                .is_some_and(|presenter| presenter.set_chrome(scene))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scene;
            false
        }
    }

    /// Plan 220 S4.2c: the host's reason for drawing on the texture route
    /// (the window system took no child); `None` clears it. The surface's
    /// status carries it in its message.
    pub fn set_native_fallback_reason(&self, reason: Option<String>) {
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::CpuFallbackReason(reason));
        }
    }

    /// Takes the layer out of its window; the presenter stops drawing until
    /// the next [`attach`](Self::attach). The feed and the surface stay.
    pub fn detach(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.native.layer = None;
        }
        #[cfg(target_os = "linux")]
        {
            self.native.presenter = None;
            // GPUI's image, if on it, stays (the UI holds its waker) but
            // takes no frames until the next attach.
            self.native.image.attached = false;
            self.native.image.set_hidden(true);
            if let Some(feed) = &self.feed {
                feed.send(FeedCommand::CpuPresenter(None));
            }
        }
        // Windows keeps its presenter (the UI holds its waker): it hides
        // and stops taking frames until the next attach.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.native.attached = false;
            self.native.set_hidden(true);
            if let Some(feed) = &self.feed {
                feed.send(FeedCommand::CpuPresenter(None));
            }
        }
        self.rect = None;
        self.geometry = None;
        self.bounds_invalidated.store(true, Ordering::Relaxed);
        self.native.present_into_layer(false);
    }

    pub fn attached(&self) -> bool {
        self.native.has_layer()
    }

    /// The UI laid the placeholder out: the layer follows in the same pass,
    /// and the surface's bounds follow the layer. Returns true when the
    /// layer's frame changed.
    pub fn place(&mut self, rect: LayerRect, geometry: WindowGeometry) -> bool {
        let previous_rect = self.rect.replace(rect);
        let previous_geometry = self.geometry.replace(geometry);
        let changed = self.native.set_frame(rect, &geometry);
        if previous_rect != Some(rect)
            || previous_geometry != Some(geometry)
            || self.bounds_invalidated.load(Ordering::Relaxed)
        {
            self.send_bounds();
        }
        changed
    }

    fn send_bounds(&mut self) {
        let (Some(rect), Some(geometry)) = (self.rect, self.geometry) else {
            return;
        };
        let mut bounds = surface_bounds(&geometry, rect, self.canvas, self.corner_radius);
        bounds.visible = Some(self.visible && rect.width > 0.0 && rect.height > 0.0);
        let bounds = PlacedBounds::new(rect, bounds);
        if !self.bounds_invalidated.swap(false, Ordering::Relaxed)
            && self
                .last_bounds
                .as_ref()
                .is_some_and(|last| last.matches(&bounds))
        {
            return;
        }
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::Bounds(bounds.surface.clone()));
        }
        self.last_bounds = Some(bounds);
    }

    /// The host's visibility decision: a hidden layer draws nothing and the
    /// surface's record says `visible: false`. The reason is the host's.
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        // The watchdog holds while the host hides the video on purpose
        // (only here: a route handover's own layer hiding isn't the host's).
        if let Some(handle) = self.telemetry_handle()
            && let Ok(mut t) = handle.lock()
        {
            t.hidden_by_host = !visible;
        }
        self.send_bounds();
        self.apply_layer_hidden();
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    /// The host's words cover the picture (a failure or a permission wait):
    /// the layer hides while the surface, the feed and the watchdog go on,
    /// so the Preview can still recover and Retry can still rearm it. Not a
    /// host hide: the watchdog's `hidden_by_host` hold stays as it is, and
    /// the frames the hidden presenter holds stay its evidence.
    pub fn set_covered(&mut self, covered: bool) {
        if self.covered == covered {
            return;
        }
        self.covered = covered;
        if let Some(handle) = self.telemetry_handle()
            && let Ok(mut t) = handle.lock()
        {
            t.covered = covered;
        }
        self.apply_layer_hidden();
    }

    /// The host says a performance check holds the Preview's last picture
    /// (Electron's `previewHold: 'performance-check'`): the watchdog stands
    /// down until it lets go, as while the host hides the video.
    pub fn set_held_by_check(&mut self, held: bool) {
        if let Some(handle) = self.telemetry_handle()
            && let Ok(mut t) = handle.lock()
        {
            t.held_by_check = held;
        }
    }

    /// The host's corner radius (the rounded slot; square in the Preview
    /// window), for the surface's record.
    pub fn set_corner_radius(&mut self, radius: f64) {
        if self.corner_radius == radius {
            return;
        }
        self.corner_radius = radius;
        self.send_bounds();
    }

    /// The bounds last handed to the feed.
    pub fn last_bounds(&self) -> Option<&PreviewSurfaceBounds> {
        self.last_bounds.as_ref().map(|bounds| &bounds.surface)
    }

    /// The layer's drawable in backing pixels, and its contents scale.
    pub fn drawable(&self) -> Option<((f64, f64), f64)> {
        self.native.drawable()
    }

    /// Whether the presenter committed a frame within `within` (Electron's
    /// placement authority: `NATIVE_PREVIEW_NATIVE_AUTHORITY_MS`).
    pub fn presented_within(&self, within: Duration) -> bool {
        self.telemetry()
            .last_commit_at
            .is_some_and(|at| at.elapsed() <= within)
    }

    /// `present-kick`'s UI half: the layer's frame again, in one transaction.
    pub fn kick(&mut self) {
        if self.bounds_invalidated.load(Ordering::Relaxed) {
            self.send_bounds();
        }
        self.native.reapply_frame();
    }

    /// Retry preview (Electron's `refreshPreview`, P117/P146): after a
    /// failure or a stall, the watchdog starts the first-frame contract
    /// again with a fresh budget and healing ladder, the Studio's scene is
    /// committed again, and the freshest frame goes through once more. The
    /// host rebuilds its native path first ([`Self::reset_native_path`]),
    /// on the window that holds the layer, so this one is platform-free.
    pub fn rearm(&mut self) {
        self.bounds_invalidated.store(true, Ordering::Relaxed);
        self.send_bounds();
        let count = self.rearm.fetch_add(1, Ordering::Relaxed) + 1;
        self.logger.log(
            Level::Info,
            &format!("[preview] retry preview ({count}): the first-frame contract starts again"),
        );
        if let Some(feed) = &self.feed {
            // The answer (the committed revision, or why not) is the log's.
            let (answer, _) = tokio::sync::oneshot::channel();
            feed.send(FeedCommand::CommitScene(answer));
            feed.send(FeedCommand::Kick);
        }
        self.kick();
    }

    /// `reset-native-path`: the presenter and the layer are retired and built
    /// again, and the feed gets a fresh surface. A failure leaves the native
    /// path down with its reason in the status.
    #[cfg(target_os = "macos")]
    pub fn reset_native_path(&mut self, window: &dyn HasWindowHandle) -> Result<(), String> {
        self.logger.log(
            Level::Warn,
            "[preview] reset-native-path: rebuilding the presenter and the layer",
        );
        self.native.layer = None;
        self.native.presenter = None;
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::Presenter(None));
        }
        let presenter = Presenter::start().map_err(|error| format!("Metal presenter: {error}"))?;
        if let Some(feed) = &self.feed
            && layer_presents(self.route, self.handover)
        {
            feed.send(FeedCommand::Presenter(Some(presenter.client())));
        }
        self.recreate_surface();
        self.native.presenter = Some(presenter);
        self.attach(window)
    }

    /// `reset-native-path` on Linux (S4.2c): the presenter's child is taken
    /// down and built again in `window`, and the feed gets a fresh surface
    /// (the CPU ring reader its next ring).
    #[cfg(target_os = "linux")]
    pub fn reset_native_path(&mut self, window: &dyn NativeHost) -> Result<(), String> {
        self.logger.log(
            Level::Warn,
            "[preview] reset-native-path: rebuilding the presenter's child and the surface",
        );
        self.reset_native_path_with(|element| element.attach(window))
    }

    /// The Linux reset's orders to the feed, in the order they must arrive
    /// (#3114): the old child's client leaves, `attach` builds the
    /// replacement and hands the feed its client, and only then is the
    /// surface asked for again. The feed creates the new surface as soon as
    /// it reads that order and names the sink it holds at that moment. Asked
    /// for before the attach, the create named GPUI's image, and the status
    /// said so until a later present. A failed attach still gets a fresh
    /// surface, as before.
    #[cfg(target_os = "linux")]
    fn reset_native_path_with(
        &mut self,
        attach: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.native.presenter = None;
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::CpuPresenter(None));
        }
        let attached = attach(self);
        self.recreate_surface();
        attached
    }

    /// `reset-native-path` on Windows: the feed gets a fresh surface (the
    /// CPU ring reader its next ring) and the presenter is handed over again.
    /// The presenter itself is kept: it holds no native resource, and the UI
    /// holds its waker.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn reset_native_path(&mut self) -> Result<(), String> {
        self.logger.log(
            Level::Warn,
            "[preview] reset-native-path: the surface is recreated and the presenter re-attached",
        );
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::CpuPresenter(None));
        }
        self.recreate_surface();
        self.attach()
    }

    /// Route (d)'s reset by one name on Windows and Linux: Windows'
    /// [`reset_native_path`](Self::reset_native_path).
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn reset_image_path(&mut self) -> Result<(), String> {
        self.reset_native_path()
    }

    /// `reset-native-path` on Linux's GPUI image (P143), as Windows': the
    /// feed gets a fresh surface (the CPU ring reader its next ring) and
    /// the image presenter is handed over again.
    #[cfg(target_os = "linux")]
    pub fn reset_image_path(&mut self) -> Result<(), String> {
        self.logger.log(
            Level::Warn,
            "[preview] reset-native-path: the surface is recreated and the presenter re-attached",
        );
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::CpuPresenter(None));
        }
        self.recreate_surface();
        self.attach_image()
    }

    /// The frame the UI last set.
    pub fn frame(&self) -> Option<LayerRect> {
        self.native.frame()
    }

    /// The frame Core Animation currently displays (the resize oracle).
    pub fn displayed_frame(&self) -> Option<LayerRect> {
        self.native.displayed_frame()
    }

    /// The display's refresh rate behind the window.
    pub fn display_max_fps(&self) -> Option<u32> {
        self.native.display_max_fps()
    }

    /// The screen's height in points, for [`WindowGeometry`].
    pub fn screen_height(&self) -> Option<f64> {
        self.native.screen_height()
    }

    pub fn status(&self) -> PreviewStatus {
        self.status.borrow().clone()
    }

    pub fn status_watch(&self) -> watch::Receiver<PreviewStatus> {
        self.status.clone()
    }

    pub fn telemetry(&self) -> Telemetry {
        self.feed.as_ref().map(Feed::telemetry).unwrap_or_default()
    }

    /// S3.1b: the feed's telemetry itself, for a measurement that runs off
    /// the UI thread.
    pub fn telemetry_handle(&self) -> Option<Arc<Mutex<Telemetry>>> {
        self.feed.as_ref().map(Feed::telemetry_handle)
    }

    /// S3.1b: commits the Studio's scene now (Retry preview, the scene
    /// exercise); the answer is the revision, or why not.
    pub fn commit_scene(&self) -> tokio::sync::oneshot::Receiver<Result<u64, String>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        match &self.feed {
            Some(feed) => feed.send(FeedCommand::CommitScene(reply)),
            None => {
                let _ = reply.send(Err("The preview is stopped.".to_string()));
            }
        }
        answer
    }

    /// S3.1b: the smokes' suspend (the surface goes down and stays down)
    /// and resume.
    pub fn suspend(&self, on: bool) {
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::Suspend(on));
        }
    }

    /// The Preview is closed (true) or open again (false). Closed, the
    /// backend's surface goes down and nothing presents (Electron destroys
    /// its native host on close); open, the surface is created again and the
    /// first-frame contract starts from the top. The feed acts only on a
    /// change, so the host may say it on every visibility pass.
    pub fn park(&self, on: bool) {
        if let Some(feed) = &self.feed {
            feed.send(FeedCommand::Park(on));
        }
    }

    /// No Preview is on screen (true: the docked slot's page is away and no
    /// Preview window is open), or one is again (false). After [`REST_AFTER`]
    /// with none on screen the feed rests: the backend's surface goes down
    /// and it renders no preview frames (recording and streaming don't use
    /// them). Shown again, the surface comes back at once and the phase
    /// never left (no "opening" words while the first frame returns). The
    /// host may say it on every visibility pass: only a change acts.
    pub fn rest(&mut self, on: bool) {
        self.host_away.send_if_modified(|away| {
            let changed = *away != on;
            *away = on;
            changed
        });
    }

    /// S3.1b: destroys and creates the backend's surface (the surface loss
    /// the smokes exercise); the feed, the presenter and the layer stay.
    pub fn recreate_surface(&self) {
        if let Some(feed) = &self.feed {
            // The feed uses its latest bounds in the create request.
            if let Some(bounds) = self.last_bounds() {
                feed.send(FeedCommand::Bounds(bounds.clone()));
            }
            feed.send(FeedCommand::RecreateSurface);
        }
    }

    /// S3.1b: the compositor's status now.
    pub fn read_compositor_status(
        &self,
    ) -> tokio::sync::oneshot::Receiver<Result<videorc_protocol::CompositorStatus, String>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        match &self.feed {
            Some(feed) => feed.send(FeedCommand::ReadCompositorStatus(reply)),
            None => {
                let _ = reply.send(Err("The preview is stopped.".to_string()));
            }
        }
        answer
    }

    /// S3.1b: takes the backend's queued native host commands.
    pub fn drain_host_commands(
        &self,
    ) -> tokio::sync::oneshot::Receiver<Result<Vec<serde_json::Value>, String>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        match &self.feed {
            Some(feed) => feed.send(FeedCommand::DrainHostCommands(reply)),
            None => {
                let _ = reply.send(Err("The preview is stopped.".to_string()));
            }
        }
        answer
    }

    /// The run's numbers (blocks the calling thread briefly; not for a
    /// runtime thread).
    pub fn report_blocking(&self) -> Option<FeedReport> {
        let feed = self.feed.as_ref()?;
        block_on_within(&self.handle, Duration::from_secs(5), feed.report()).flatten()
    }

    /// Stops the feed (lease released, surface destroyed), the watchdog, the
    /// presenter and the layer.
    pub fn stop(mut self) {
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.abort();
        }
        if let Some(rest) = self.rest.take() {
            rest.abort();
        }
        if let Some(feed) = self.feed.take() {
            self.handle.block_on(feed.stop());
        }
        #[cfg(target_os = "macos")]
        {
            self.native.layer = None;
            self.native.presenter = None;
        }
        #[cfg(target_os = "linux")]
        {
            self.native.presenter = None;
        }
    }
}

struct PlacedBounds {
    logical_rect: LayerRect,
    surface: PreviewSurfaceBounds,
}

impl PlacedBounds {
    fn new(rect: LayerRect, surface: PreviewSurfaceBounds) -> Self {
        Self {
            logical_rect: LayerRect::new(
                rect.x.round(),
                rect.y.round(),
                rect.width.round(),
                rect.height.round(),
            ),
            surface,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        // Wayland places in logical points, while the feed sizes in device
        // pixels. At fractional scales their rounding boundaries can differ.
        self.logical_rect == other.logical_rect
            && (self.surface == other.surface
                || quantized_bounds(self.surface.clone())
                    == quantized_bounds(other.surface.clone()))
    }
}

/// Compare layout in backing pixels while sending the original point values.
fn quantized_bounds(mut bounds: PreviewSurfaceBounds) -> PreviewSurfaceBounds {
    let scale = bounds.scale_factor;
    let pixels = |points: f64| (points * scale).round();
    bounds.screen_x = pixels(bounds.screen_x);
    bounds.screen_y = pixels(bounds.screen_y);
    bounds.width = pixels(bounds.width);
    bounds.height = pixels(bounds.height);
    bounds.screen_height = bounds.screen_height.map(pixels);
    bounds.host_x = bounds.host_x.map(pixels);
    bounds.host_y = bounds.host_y.map(pixels);
    bounds.host_height = bounds.host_height.map(pixels);
    bounds
}

enum Mode {
    FirstFrame { started_at: Instant, ledger: Ledger },
    Presenting { watch: PresentingWatch },
}

/// Whether opening the Preview has failed (P141/P146). The feed retries a
/// session that failed every couple of seconds on its own, and each retry
/// started the first-frame contract again, so a surface refused at once said
/// "Opening preview…" forever and one that never answered said "Preview
/// failed" only 15 s into the retry after its 30 s timeout. Electron's
/// `surfaceFailed` says "Preview failed", with Retry, once the surface's open
/// fails or times out, and keeps it until a frame or Retry. Here: a session
/// failed since the opening began (the start, the last frame shown, or
/// Retry), and the first-frame budget ran out. A surface that never answers
/// fails at its request's 30 s deadline, as in Electron; one refused at once
/// fails after the budget (15 s), not on the first of the feed's quiet
/// retries. Waiting for the engine (no session tried) is never a failure.
fn open_failed(failed_since_opening: u64, opening_ms: u64, budget_ms: u64) -> bool {
    failed_since_opening > 0 && opening_ms >= budget_ms
}

/// The phase while the feed isn't connected.
fn not_connected_phase(open_failed: bool) -> Phase {
    if open_failed {
        Phase::Fallback
    } else {
        Phase::Disconnected
    }
}

async fn watchdog(
    telemetry: Arc<Mutex<Telemetry>>,
    commands: tokio::sync::mpsc::UnboundedSender<FeedCommand>,
    notify: Arc<dyn Fn(UiRequest) + Send + Sync>,
    logger: Logger,
    status_tx: watch::Sender<PreviewStatus>,
    rearm: Arc<AtomicU64>,
    bounds_invalidated: Arc<AtomicBool>,
) {
    let mut seen_rearm = rearm.load(Ordering::Relaxed);
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut mode = Mode::FirstFrame {
        started_at: Instant::now(),
        ledger: Ledger::default(),
    };
    let mut was_connected = false;
    let mut bounds_session = None;
    // P141/P146: since when the feed has been trying to open (the start,
    // the last loss, or Retry), and how many of its sessions had failed then.
    let mut opening_since = tokio::time::Instant::now();
    let mut failures_at_opening = 0_u64;
    let mut last_frames_rendered: Option<u64> = None;
    let mut last_presented: Option<u64> = None;
    let mut last_covered: Option<u64> = None;
    // The host hid the video at the last tick.
    let mut was_hidden = false;
    let mut current = PreviewStatus::initial();
    let publish = |next: PreviewStatus, current: &mut PreviewStatus| {
        let changed = next.phase != current.phase || next.reason != current.reason;
        if changed {
            let level = match next.phase {
                Phase::Fallback | Phase::Stalled => Level::Error,
                Phase::Healing | Phase::Disconnected => Level::Warn,
                Phase::Starting | Phase::Presenting => Level::Info,
            };
            logger.log(level, &format!("[preview] {}", next.describe()));
            notify(UiRequest::Status(next.clone()));
        }
        let _ = status_tx.send(next.clone());
        *current = next;
    };
    loop {
        tick.tick().await;
        let t = match telemetry.lock() {
            Ok(t) => t.clone(),
            Err(_) => continue,
        };
        let session = (
            t.connected,
            t.failed_sessions,
            t.suspended,
            t.parked,
            t.resting,
            t.cpu_ring_open.then_some(t.cpu_ring_generation),
        );
        if bounds_session
            .replace(session)
            .is_some_and(|previous| previous != session)
        {
            bounds_invalidated.store(true, Ordering::Relaxed);
            // A new ring or rest transition can keep the same phase. Ask
            // the UI to send bounds even if the slot never lays out again.
            notify(UiRequest::Kick);
        }
        let base = |phase: Phase, reason: Option<String>| PreviewStatus {
            phase,
            reason,
            presented_frame_id: t.presented_frame_id,
            present_fps: t.present_fps(),
            frame_width: t.frame_width,
            frame_height: t.frame_height,
        };
        if !t.connected {
            was_connected = false;
            last_frames_rendered = None;
            last_presented = None;
            last_covered = None;
            // Retry preview while it can't open: "Opening preview…" again
            // until a new attempt fails.
            let rearmed = rearm.load(Ordering::Relaxed);
            if rearmed != seen_rearm {
                seen_rearm = rearmed;
                opening_since = tokio::time::Instant::now();
                failures_at_opening = t.failed_sessions;
            }
            let reason = t
                .last_error
                .clone()
                .unwrap_or_else(|| ENGINE_NOT_CONNECTED.to_string());
            let failed = open_failed(
                t.failed_sessions.saturating_sub(failures_at_opening),
                opening_since.elapsed().as_millis() as u64,
                Budgets::FIRST_FRAME.declare_fallback_after_ms,
            );
            publish(
                base(not_connected_phase(failed), Some(reason)),
                &mut current,
            );
            continue;
        }
        if t.suspended || t.parked {
            // S3.1b: the smokes' suspend (or a closed Preview's park) holds
            // the surface down on purpose: nothing to heal, and the resume
            // starts the contract again.
            was_connected = false;
            last_frames_rendered = None;
            last_presented = None;
            last_covered = None;
            let reason = if t.suspended {
                SUSPENDED_REASON
            } else {
                PARKED_REASON
            };
            // Held down on purpose: the opening starts again at the resume.
            opening_since = tokio::time::Instant::now();
            failures_at_opening = t.failed_sessions;
            publish(
                base(Phase::Starting, Some(reason.to_string())),
                &mut current,
            );
            continue;
        }
        // #3631: the engine came back, but a performance check holds the
        // Preview before its first picture. What the lost engine left on
        // screen ("Preview failed") is over, and the time under the check
        // is no part of the opening: it starts when the check ends. Only
        // with a live surface, so one that is refused still says it failed.
        let no_picture_yet = !was_connected || matches!(mode, Mode::FirstFrame { .. });
        if t.held_by_check && t.surface_live && no_picture_yet {
            opening_since = tokio::time::Instant::now();
            failures_at_opening = t.failed_sessions;
            if matches!(current.phase, Phase::Fallback | Phase::Disconnected) {
                publish(base(Phase::Starting, None), &mut current);
            }
        }
        if t.hidden_by_host || t.held_by_check || t.resting {
            // The host hid the video on purpose (its page is away, a dialog
            // is over the slot), the feed rests (no Preview on screen), or a
            // performance check holds its last picture (`previewHold`):
            // nothing on screen to judge, and nothing to heal. Unlike a
            // park, the contract isn't reset: the phase stays,
            // so a Preview that was presenting is still presenting when it
            // shows again. ogre, 2026-11-26: 30 s away read "Preview failed".
            // The frame counters restart where they stand at the return.
            was_hidden = true;
            continue;
        }
        if std::mem::take(&mut was_hidden) {
            resume_after_hidden(&mut mode);
            // The frame counters held still while hidden; judge advancing
            // from where they stand now. Forgetting them made the last frame
            // shown before the hide count as a new one, so a Preview that
            // never presents (a release build's black stage) read
            // "presenting" for three ticks on every return to the Studio.
            last_frames_rendered = Some(t.frames_rendered);
            last_presented = Some(t.presented_frame_id);
            last_covered = Some(t.covered_frames);
        }
        let rearmed = rearm.load(Ordering::Relaxed);
        if rearmed != seen_rearm {
            // Retry preview: opening starts again too.
            opening_since = tokio::time::Instant::now();
            failures_at_opening = t.failed_sessions;
        }
        if !was_connected || rearmed != seen_rearm {
            // A fresh session, or Retry preview: the first-frame contract
            // starts again, its budget and its ladder from the top.
            was_connected = true;
            seen_rearm = rearmed;
            last_frames_rendered = None;
            last_presented = None;
            last_covered = None;
            mode = Mode::FirstFrame {
                started_at: Instant::now(),
                ledger: Ledger::default(),
            };
        }
        // Covered by the host's words, the presenter holds each frame without
        // drawing it: the frames it holds still say the feed is healthy.
        let covered_advancing = t.covered
            && t.covered_frames > 0
            && last_covered.is_none_or(|last| t.covered_frames > last);
        let presentation_advancing = (t.presented_frame_id > 0
            && last_presented.is_none_or(|last| t.presented_frame_id > last))
            || covered_advancing;
        let ring_advancing = t.cpu_ring_open && presentation_advancing;
        let source_live = if t.cpu_ring_open {
            t.cpu_source_live
        } else {
            None
        };
        let readback = source_live.is_some();
        let frames_advancing = ring_advancing
            || (!readback
                && t.frames_rendered > 0
                && last_frames_rendered.is_none_or(|last| t.frames_rendered > last));
        let (compositor_scene_revision, compositor_frame_scene_revision) = program_scene_revisions(
            t.compositor_scene_revision,
            t.compositor_frame_scene_revision,
            readback || (ring_advancing && t.presented_scene_revision.is_some()),
            t.presented_scene_revision,
        );
        last_frames_rendered = Some(t.frames_rendered);
        last_presented = Some(t.presented_frame_id);
        last_covered = Some(t.covered_frames);
        let snapshot = Snapshot {
            elapsed_ms: 0,
            surface_live: t.surface_live,
            native_presenting: t.presenter_attached,
            source_live,
            frames_advancing,
            presentation_advancing,
            renderer_scene_revision: t.renderer_scene_revision,
            compositor_scene_revision,
            compositor_frame_scene_revision,
            metal_target_present: t.metal_target_present,
        };
        let missing_sources = first_frame::presenting_without_live_sources(&snapshot);
        if missing_sources && matches!(&mode, Mode::FirstFrame { .. }) {
            mode = Mode::Presenting {
                watch: PresentingWatch::default(),
            };
        }
        let mut next_mode = None;
        let next = match &mut mode {
            Mode::FirstFrame { started_at, ledger } => {
                let snapshot = Snapshot {
                    elapsed_ms: started_at.elapsed().as_millis() as u64,
                    ..snapshot
                };
                let (assessment, next_ledger) = first_frame::assess_first_frame(
                    &snapshot,
                    ledger,
                    &Budgets::FIRST_FRAME,
                    false,
                );
                *ledger = next_ledger;
                // A retry of a session that failed: still "Preview failed"
                // until a frame shows (Electron keeps `failed` until then).
                let failed = open_failed(
                    t.failed_sessions.saturating_sub(failures_at_opening),
                    opening_since.elapsed().as_millis() as u64,
                    Budgets::FIRST_FRAME.declare_fallback_after_ms,
                );
                match assessment {
                    Assessment::Met => {
                        next_mode = Some(Mode::Presenting {
                            watch: PresentingWatch::default(),
                        });
                        base(Phase::Presenting, None)
                    }
                    Assessment::Pending { reason } if failed => {
                        base(Phase::Fallback, t.last_error.clone().or(Some(reason)))
                    }
                    Assessment::Pending { reason } => base(Phase::Starting, Some(reason)),
                    Assessment::Heal { action, reason } => {
                        heal(action, &reason, &commands, &notify, &logger);
                        let phase = if failed {
                            Phase::Fallback
                        } else {
                            Phase::Healing
                        };
                        base(phase, Some(reason))
                    }
                    Assessment::Fallback { reason } => {
                        // Declared, with the blocked link; the presenting
                        // watch takes over so a revival is still noticed.
                        next_mode = Some(Mode::Presenting {
                            watch: PresentingWatch::default(),
                        });
                        base(Phase::Fallback, Some(reason))
                    }
                }
            }
            Mode::Presenting { watch } => {
                let (presenting, next_watch) = first_frame::assess_presenting(
                    &snapshot,
                    watch,
                    TICK.as_millis() as u64,
                    &PresentingWatchBudgets::DEFAULT,
                );
                *watch = next_watch;
                match presenting {
                    Presenting::Presenting => base(Phase::Presenting, None),
                    Presenting::Observing { reason } if missing_sources => {
                        base(Phase::Presenting, Some(reason))
                    }
                    // Below the threshold: silent, the status stays.
                    Presenting::Observing { .. } => {
                        let mut status = base(current.phase, current.reason.clone());
                        if current.phase == Phase::Presenting {
                            status.reason = None;
                        }
                        status
                    }
                    Presenting::Heal { action, reason } => {
                        heal(action, &reason, &commands, &notify, &logger);
                        base(Phase::Healing, Some(reason))
                    }
                    Presenting::Stalled { reason } => base(Phase::Stalled, Some(reason)),
                }
            }
        };
        if let Some(next_mode) = next_mode {
            mode = next_mode;
        }
        if next.phase == Phase::Presenting {
            // A frame shows: a later loss opens from here.
            opening_since = tokio::time::Instant::now();
            failures_at_opening = t.failed_sessions;
        }
        publish(next, &mut current);
    }
}

/// A read-back frame carries its own scene evidence, including when its
/// scene is unknown. The suspended compositor cannot vouch for that frame.
fn program_scene_revisions(
    compositor: Option<u64>,
    compositor_frame: Option<u64>,
    use_ring: bool,
    ring_revision: Option<u64>,
) -> (Option<u64>, Option<u64>) {
    if use_ring {
        (ring_revision, ring_revision)
    } else {
        (compositor, compositor_frame)
    }
}

/// The host shows the video again after hiding it: the contract's clocks
/// start fresh, so the hidden stretch counts as neither a first frame's wait
/// nor a stall. The phase stays; if the frames really stopped, the ladder
/// takes it from there.
fn resume_after_hidden(mode: &mut Mode) {
    match mode {
        Mode::FirstFrame { started_at, ledger } => {
            *started_at = Instant::now();
            *ledger = Ledger::default();
        }
        Mode::Presenting { watch } => *watch = PresentingWatch::default(),
    }
}

fn heal(
    action: HealingAction,
    reason: &str,
    commands: &tokio::sync::mpsc::UnboundedSender<FeedCommand>,
    notify: &Arc<dyn Fn(UiRequest) + Send + Sync>,
    logger: &Logger,
) {
    logger.log(
        Level::Warn,
        &format!("[preview] healing: {} ({reason})", action.as_str()),
    );
    match action {
        HealingAction::PresentKick => {
            let _ = commands.send(FeedCommand::Kick);
            notify(UiRequest::Kick);
        }
        HealingAction::ResyncScene => {
            let _ = commands.send(FeedCommand::ResyncScene);
        }
        HealingAction::ResetNativePath => notify(UiRequest::ResetNativePath),
    }
}

/// Runs `work` to completion on a thread that is not a runtime thread, giving up
/// after `limit` (`None`). The timeout is built inside the runtime's context:
/// `Handle::block_on(tokio::time::timeout(..))` builds its timer before the
/// runtime is entered and panics with "there is no reactor running".
fn block_on_within<F: std::future::Future>(
    handle: &tokio::runtime::Handle,
    limit: Duration,
    work: F,
) -> Option<F::Output> {
    handle
        .block_on(async { tokio::time::timeout(limit, work).await })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element on `feed` with no watchdog and nothing attached.
    #[cfg(target_os = "linux")]
    fn element_on(feed: Feed) -> PreviewElement {
        PreviewElement {
            handle: tokio::runtime::Handle::current(),
            feed: Some(feed),
            native: Native::start().unwrap(),
            rect: None,
            geometry: None,
            canvas: Canvas::Slot,
            corner_radius: 0.0,
            visible: true,
            covered: false,
            last_bounds: None,
            bounds_invalidated: Arc::new(AtomicBool::new(false)),
            route: Route::Layer,
            handover: None,
            texture: None,
            watchdog: None,
            status: watch::channel(PreviewStatus::initial()).1,
            rearm: Arc::new(AtomicU64::new(0)),
            host_away: watch::channel(false).0,
            occluded: watch::channel(false).0,
            rest: None,
            logger: Logger::silent(),
        }
    }

    /// #3114: a native reset on Linux asked for the new surface before the
    /// replacement child was attached, so the create named GPUI's image
    /// for a Wayland subsurface or an X11 child window. The replacement's
    /// client now reaches the feed first, and the create names its backing.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_native_reset_creates_the_surface_on_the_replacement_childs_backing() {
        use crate::linux::{Backing, PresenterClient};
        use videorc_protocol::PreviewSurfaceBacking;
        for backing in [Backing::WaylandSubsurface, Backing::X11ChildWindow] {
            let (feed, mut inbox) = Feed::for_test();
            let mut element = element_on(feed);
            let replacement = crate::CpuPresenterClient::Child(PresenterClient::for_test(backing));
            // What `attach` does once the child is built (`apply_sinks`).
            let attach = |element: &mut PreviewElement| {
                let feed = element.feed.as_ref().expect("the element has a feed");
                feed.send(FeedCommand::CpuPresenter(Some(replacement.clone())));
                Ok(())
            };
            element.reset_native_path_with(attach).unwrap();
            let orders: Vec<FeedCommand> = std::iter::from_fn(|| inbox.try_recv().ok()).collect();
            assert!(matches!(
                orders.first(),
                Some(FeedCommand::CpuPresenter(None))
            ));
            assert_eq!(
                crate::feed::backing_named_at_recreate(orders),
                Some(backing.protocol())
            );

            // The order before the fix: the create named GPUI's image.
            let asked_first = vec![
                FeedCommand::CpuPresenter(None),
                FeedCommand::RecreateSurface,
                FeedCommand::CpuPresenter(Some(replacement)),
            ];
            assert_eq!(
                crate::feed::backing_named_at_recreate(asked_first),
                Some(PreviewSurfaceBacking::GpuiImage)
            );
        }
    }

    #[test]
    fn bounds_comparison_requires_both_logical_points_and_device_pixels_to_match() {
        let placed = |rect, scale_factor| {
            let window = WindowGeometry {
                screen_x: 40.0,
                screen_y: 60.0,
                content_width: 800.0,
                content_height: 600.0,
                screen_height: 1000.0,
                scale_factor,
            };
            PlacedBounds::new(rect, surface_bounds(&window, rect, Canvas::Slot, 0.0))
        };
        let rect = LayerRect::new(10.0, 20.0, 100.0, 60.0);
        for scale in [1.25, 1.4, 2.0] {
            let base = placed(rect, scale);
            let jitter = placed(
                LayerRect {
                    width: 100.1,
                    ..rect
                },
                scale,
            );
            assert!(base.matches(&jitter), "jitter at {scale}x");

            let pixel_resize = placed(
                LayerRect {
                    width: 100.45,
                    ..rect
                },
                scale,
            );
            assert_eq!(base.logical_rect, pixel_resize.logical_rect);
            assert!(
                !base.matches(&pixel_resize),
                "device-pixel resize at {scale}x"
            );

            let before = LayerRect::new(10.49, 20.49, 100.49, 60.49);
            let before_bounds = placed(before, scale);
            for after in [
                LayerRect { x: 10.51, ..before },
                LayerRect { y: 20.51, ..before },
                LayerRect {
                    width: 100.51,
                    ..before
                },
                LayerRect {
                    height: 60.51,
                    ..before
                },
            ] {
                let after_bounds = placed(after, scale);
                assert_eq!(
                    quantized_bounds(before_bounds.surface.clone()),
                    quantized_bounds(after_bounds.surface.clone()),
                );
                assert!(
                    !before_bounds.matches(&after_bounds),
                    "logical move or resize at {scale}x"
                );
            }
        }
        assert!(!placed(rect, 1.4).matches(&placed(rect, 1.401)));
    }

    #[tokio::test]
    async fn the_watchdog_requests_bounds_without_a_status_change() {
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.presenter_attached = true;
        initial.cpu_ring_open = true;
        initial.cpu_ring_generation = 1;
        initial.presented_frame_id = 1;
        initial.presented_scene_revision = Some(1);
        initial.renderer_scene_revision = Some(1);
        initial.metal_target_present = true;
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (requests, mut ui) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let invalidated = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(move |request| requests.send(request).unwrap()),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            invalidated.clone(),
        ));

        let deadline = TICK * 4;
        let first = tokio::time::timeout(deadline, ui.recv()).await.unwrap();
        assert!(
            matches!(first, Some(UiRequest::Status(status)) if status.phase == Phase::Presenting)
        );
        {
            let mut t = telemetry.lock().unwrap();
            t.cpu_ring_generation += 1;
            t.presented_frame_id += 1;
        }
        let request = tokio::time::timeout(deadline, ui.recv()).await.unwrap();
        assert_eq!(request, Some(UiRequest::Kick));
        assert!(invalidated.swap(false, Ordering::Relaxed));

        telemetry.lock().unwrap().resting = true;
        let request = tokio::time::timeout(deadline, ui.recv()).await.unwrap();
        assert_eq!(request, Some(UiRequest::Kick));
        assert!(invalidated.load(Ordering::Relaxed));
        assert_eq!(status.borrow().phase, Phase::Presenting);
        task.abort();
    }

    #[tokio::test]
    async fn frames_held_under_the_hosts_words_keep_the_watchdog_from_healing() {
        // Linux hides the child under a failure card: its presenter holds each
        // frame without drawing it, so `presented_frame_id` stands still.
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.presenter_attached = true;
        initial.cpu_ring_open = true;
        initial.cpu_ring_generation = 1;
        initial.presented_frame_id = 1;
        initial.presented_scene_revision = Some(1);
        initial.renderer_scene_revision = Some(1);
        initial.metal_target_present = true;
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, mut inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        let holding = tokio::spawn({
            let telemetry = telemetry.clone();
            async move {
                loop {
                    tokio::time::sleep(TICK / 4).await;
                    telemetry.lock().unwrap().covered_frames += 1;
                }
            }
        });
        let healed = |inbox: &mut tokio::sync::mpsc::UnboundedReceiver<FeedCommand>| {
            std::iter::from_fn(|| inbox.try_recv().ok())
                .any(|command| matches!(command, FeedCommand::Kick | FeedCommand::ResyncScene))
        };

        tokio::time::sleep(TICK * 2).await;
        assert_eq!(status.borrow().phase, Phase::Presenting);
        telemetry.lock().unwrap().covered = true;
        tokio::time::sleep(TICK * 5).await;
        assert!(!healed(&mut inbox), "held frames are the feed's evidence");
        assert_eq!(status.borrow().phase, Phase::Presenting);

        // Uncovered, the same held frames prove nothing on screen.
        telemetry.lock().unwrap().covered = false;
        tokio::time::sleep(TICK * 5).await;
        assert!(healed(&mut inbox), "a frozen screen still heals");
        holding.abort();
        task.abort();
    }

    /// #3631: a restart of the engine left "Preview failed" on screen for as
    /// long as a performance check then held the Preview, 50 s in one start.
    #[tokio::test(start_paused = true)]
    async fn a_check_after_an_engine_restart_shows_the_preview_opening_not_failed() {
        let phase_after = |change: fn(&mut Telemetry), telemetry: &Arc<Mutex<Telemetry>>| {
            change(&mut telemetry.lock().unwrap());
            tokio::time::sleep(TICK * 3)
        };
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        let phase = || status.borrow().phase;

        // The engine is lost for longer than an opening may take.
        telemetry.lock().unwrap().failed_sessions = 1;
        tokio::time::sleep(Duration::from_millis(
            Budgets::FIRST_FRAME.declare_fallback_after_ms + 1_000,
        ))
        .await;
        assert_eq!(phase(), Phase::Fallback);

        // Connected again under the check, but the surface is not up: a
        // surface that is refused keeps saying so.
        phase_after(
            |t| {
                t.connected = true;
                t.held_by_check = true;
            },
            &telemetry,
        )
        .await;
        assert_eq!(phase(), Phase::Fallback);

        phase_after(|t| t.surface_live = true, &telemetry).await;
        assert_eq!(phase(), Phase::Starting, "it opens; the check holds it");

        // The check ends: the old failure does not come back while the
        // first picture is on its way.
        phase_after(|t| t.held_by_check = false, &telemetry).await;
        assert_ne!(phase(), Phase::Fallback);
        task.abort();
    }

    /// Neon's reading of #3634: the time under a long check counted as time
    /// spent opening, so one failed session right after it said "Preview
    /// failed" at once.
    #[tokio::test(start_paused = true)]
    async fn a_long_check_is_no_part_of_the_time_the_preview_may_take_to_open() {
        let budget = Duration::from_millis(Budgets::FIRST_FRAME.declare_fallback_after_ms);
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.held_by_check = true;
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        let phase = || status.borrow().phase;

        tokio::time::sleep(budget * 3).await;
        assert_eq!(phase(), Phase::Starting);

        // The check ends, and the session fails before the first picture.
        telemetry.lock().unwrap().held_by_check = false;
        tokio::time::sleep(TICK * 3).await;
        {
            let mut t = telemetry.lock().unwrap();
            t.connected = false;
            t.surface_live = false;
            t.failed_sessions += 1;
        }
        tokio::time::sleep(TICK * 3).await;
        assert_eq!(phase(), Phase::Disconnected, "the feed tries again first");

        // Still nothing after the full time: now it has failed.
        tokio::time::sleep(budget).await;
        assert_eq!(phase(), Phase::Fallback);
        task.abort();
    }

    /// The other side of it: a check never takes a running Preview back to
    /// its start.
    #[tokio::test(start_paused = true)]
    async fn a_check_leaves_a_running_preview_as_it_is() {
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.presenter_attached = true;
        initial.cpu_ring_open = true;
        initial.presented_frame_id = 1;
        initial.presented_scene_revision = Some(1);
        initial.renderer_scene_revision = Some(1);
        initial.metal_target_present = true;
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        tokio::time::sleep(TICK / 2).await;
        assert_eq!(status.borrow().phase, Phase::Presenting);
        telemetry.lock().unwrap().held_by_check = true;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(status.borrow().phase, Phase::Presenting);
        task.abort();
    }

    /// Plan 261's speed check, 2026-12-14: a Preview that showed one black
    /// frame and never another read "presenting" (a bare black stage) for
    /// about 2.3 s on every return to the Studio, then "Opening preview…"
    /// again. The last frame before the hide is not a new frame.
    #[tokio::test(start_paused = true)]
    async fn a_return_to_the_studio_is_not_a_new_frame() {
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.presenter_attached = true;
        initial.metal_target_present = true;
        initial.renderer_scene_revision = Some(1);
        initial.compositor_scene_revision = Some(1);
        initial.compositor_frame_scene_revision = Some(1);
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, mut status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        // One status per tick the watchdog judges.
        async fn next(status: &mut watch::Receiver<PreviewStatus>) -> Phase {
            status.changed().await.unwrap();
            status.borrow_and_update().phase
        }

        assert_eq!(next(&mut status).await, Phase::Starting);
        // The one frame the stage ever shows.
        {
            let mut t = telemetry.lock().unwrap();
            t.presented_frame_id = 1;
            t.frames_rendered = 1;
        }
        assert_eq!(next(&mut status).await, Phase::Presenting);
        // It never advances again: the presenting watch heals.
        let mut phase = Phase::Presenting;
        for _ in 0..4 {
            phase = next(&mut status).await;
        }
        assert_eq!(phase, Phase::Healing);

        // Away from the Studio: the watchdog holds (no status sent).
        telemetry.lock().unwrap().hidden_by_host = true;
        tokio::time::sleep(TICK * 4).await;
        telemetry.lock().unwrap().hidden_by_host = false;
        status.mark_unchanged();
        for tick in 0..6 {
            assert_eq!(
                next(&mut status).await,
                Phase::Healing,
                "tick {tick} after the return, with no new frame"
            );
        }

        // A real frame after the return still presents at once.
        {
            let mut t = telemetry.lock().unwrap();
            t.presented_frame_id = 2;
            t.frames_rendered = 2;
        }
        assert_eq!(next(&mut status).await, Phase::Presenting);
        task.abort();
    }

    /// The same return, under the host's words: frames the presenter held
    /// (covered) while the Preview was away are not new frames either, so a
    /// healing CPU-ring Preview doesn't read "presenting" on the return.
    #[tokio::test(start_paused = true)]
    async fn frames_held_while_away_are_not_new_frames_on_the_return() {
        let mut initial = Telemetry::default();
        initial.connected = true;
        initial.surface_live = true;
        initial.presenter_attached = true;
        initial.cpu_ring_open = true;
        initial.cpu_ring_generation = 1;
        initial.metal_target_present = true;
        initial.renderer_scene_revision = Some(1);
        initial.presented_scene_revision = Some(1);
        initial.compositor_scene_revision = Some(1);
        initial.compositor_frame_scene_revision = Some(1);
        let telemetry = Arc::new(Mutex::new(initial));
        let (commands, _inbox) = tokio::sync::mpsc::unbounded_channel();
        let (status_tx, mut status) = watch::channel(PreviewStatus::initial());
        let task = tokio::spawn(watchdog(
            telemetry.clone(),
            commands,
            Arc::new(|_| {}),
            Logger::silent(),
            status_tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        ));
        async fn next(status: &mut watch::Receiver<PreviewStatus>) -> Phase {
            status.changed().await.unwrap();
            status.borrow_and_update().phase
        }

        assert_eq!(next(&mut status).await, Phase::Starting);
        {
            let mut t = telemetry.lock().unwrap();
            t.presented_frame_id = 1;
            t.frames_rendered = 1;
        }
        assert_eq!(next(&mut status).await, Phase::Presenting);
        let mut phase = Phase::Presenting;
        for _ in 0..4 {
            phase = next(&mut status).await;
        }
        assert_eq!(phase, Phase::Healing);

        // Away, under the words: the presenter holds frames meanwhile.
        {
            let mut t = telemetry.lock().unwrap();
            t.hidden_by_host = true;
            t.covered = true;
            t.covered_frames = 5;
        }
        tokio::time::sleep(TICK * 4).await;
        telemetry.lock().unwrap().hidden_by_host = false;
        status.mark_unchanged();
        for tick in 0..6 {
            assert_eq!(
                next(&mut status).await,
                Phase::Healing,
                "tick {tick} after the return, with no frame held since"
            );
        }

        // A frame held after the return is the feed's evidence again.
        telemetry.lock().unwrap().covered_frames = 6;
        assert_eq!(next(&mut status).await, Phase::Presenting);
        task.abort();
    }

    #[test]
    fn a_blocking_wait_from_a_plain_thread_neither_panics_nor_hangs() {
        // report_blocking is called from the host's own thread, not a runtime
        // thread. The old shape (the timeout as block_on's argument) panicked
        // there with "there is no reactor running".
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let answered = std::thread::spawn({
            let handle = handle.clone();
            move || block_on_within(&handle, Duration::from_secs(5), async { 7 })
        })
        .join()
        .expect("the calling thread must not panic");
        assert_eq!(answered, Some(7));

        let started = Instant::now();
        let gave_up = std::thread::spawn(move || {
            block_on_within(&handle, Duration::from_millis(50), async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                7
            })
        })
        .join()
        .expect("the calling thread must not panic");
        assert_eq!(gave_up, None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_hidden_stretch_counts_as_neither_a_wait_nor_a_stall() {
        // ogre, 2026-11-26: the Studio page away (or a dialog over the
        // slot) for 30 s read "Preview failed". Showing it again restarts
        // the first frame's budget and forgets the presenting watch's tally.
        let long_ago = Instant::now() - std::time::Duration::from_secs(60);
        let mut waiting = Mode::FirstFrame {
            started_at: long_ago,
            ledger: Ledger::default(),
        };
        resume_after_hidden(&mut waiting);
        assert!(matches!(
            waiting,
            Mode::FirstFrame { started_at, .. } if started_at.elapsed().as_secs() < 5
        ));

        let mut presenting = Mode::Presenting {
            watch: PresentingWatch::default(),
        };
        resume_after_hidden(&mut presenting);
        assert!(matches!(
            presenting,
            Mode::Presenting { ref watch } if *watch == PresentingWatch::default()
        ));
    }

    #[test]
    fn the_rings_current_frame_owns_its_scene_evidence() {
        assert_eq!(
            program_scene_revisions(Some(5), Some(4), true, Some(7)),
            (Some(7), Some(7))
        );
        assert_eq!(
            program_scene_revisions(Some(7), Some(7), true, None),
            (None, None),
            "an untagged frame cannot inherit the last reported scene"
        );
        assert_eq!(
            program_scene_revisions(Some(5), Some(4), false, None),
            (Some(5), Some(4))
        );
    }

    #[test]
    fn the_routes_name_themselves() {
        assert_eq!(Route::parse("layer"), Some(Route::Layer));
        assert_eq!(Route::parse("texture"), Some(Route::Texture));
        assert_eq!(Route::parse("Texture"), None);
        assert_eq!(Route::Layer.as_str(), "layer");
        assert_eq!(Route::Texture.as_str(), "texture");
    }

    /// The handover table: the old route keeps showing until the new one has
    /// drawn; the layer presents hidden on its way back.
    #[test]
    fn the_layer_shows_and_presents_by_route_and_handover() {
        let now = Instant::now();
        let towards_texture = Handover::ToTexture {
            started_at: now,
            drawn: 0,
        };
        let towards_layer = Handover::ToLayer {
            started_at: now,
            layer_presented_before: 0,
        };
        let to_texture = Some(towards_texture);
        let to_layer = Some(towards_layer);
        // Settled layer route: the layer shows and presents, no texture.
        assert!(layer_shown(Route::Layer, None));
        assert!(layer_presents(Route::Layer, None));
        assert!(!texture_showing(Route::Layer, None));
        // Towards the texture route: the layer stays until the texture drew.
        assert!(layer_shown(Route::Texture, to_texture));
        assert!(layer_presents(Route::Texture, to_texture));
        assert!(texture_showing(Route::Texture, to_texture));
        // Settled texture route: the layer is hidden and idle.
        assert!(!layer_shown(Route::Texture, None));
        assert!(!layer_presents(Route::Texture, None));
        assert!(texture_showing(Route::Texture, None));
        // Towards the layer route: the layer presents hidden, the texture
        // keeps showing.
        assert!(!layer_shown(Route::Layer, to_layer));
        assert!(layer_presents(Route::Layer, to_layer));
        assert!(texture_showing(Route::Layer, to_layer));
        assert_eq!(towards_texture.target(), Route::Texture);
        assert_eq!(towards_layer.target(), Route::Layer);
    }

    #[test]
    fn a_feed_that_cannot_open_says_preview_failed_after_the_budget() {
        let budget = Budgets::FIRST_FRAME.declare_fallback_after_ms;
        // Waiting for the engine: no session tried, however long.
        assert!(!open_failed(0, budget * 4, budget));
        // A surface refused at once: still opening within the budget...
        assert!(!open_failed(3, budget - 1, budget));
        // ...and failed once the budget ran out.
        assert!(open_failed(3, budget, budget));
        // A surface that never answers fails at its 30 s request deadline.
        assert!(open_failed(1, 30_000, budget));
        // The slot words: Electron's "Preview failed" (with Retry), else
        // "Opening preview…".
        assert_eq!(
            crate::words::phase(not_connected_phase(true)),
            Some(crate::words::FAILED)
        );
        assert_eq!(
            crate::words::phase(not_connected_phase(false)),
            Some(crate::words::OPENING)
        );
    }

    #[test]
    fn the_reason_reaches_the_log_line_and_the_slot_says_the_phase() {
        let mut status = PreviewStatus::initial();
        assert_eq!(status.phase, Phase::Disconnected);
        assert_eq!(status.reason.as_deref(), Some(ENGINE_NOT_CONNECTED));
        assert_eq!(
            crate::words::phase(status.phase),
            Some(crate::words::OPENING)
        );
        status.phase = Phase::Fallback;
        status.reason = Some("Compositor frames are not advancing.".to_string());
        assert!(status.describe().starts_with("fallback: Compositor"));
        assert_eq!(
            crate::words::phase(status.phase),
            Some(crate::words::FAILED)
        );
        status.phase = Phase::Presenting;
        status.reason = None;
        assert_eq!(crate::words::phase(status.phase), None);
    }
}

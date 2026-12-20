//! The preview element's GPUI side (plan 260 S2.3a, lane L1): the docked
//! slot on the Studio page and the floating Preview window, both showing
//! `videorc-preview`'s element: on macOS a `CAMetalLayer` presented on its
//! own thread from the backend's IOSurface ring, with the first-frame and
//! presenting contracts and their healing ladder. GPUI never redraws per
//! video frame; it notifies only when the slot's words change.
//!
//! What each slot says while no frame shows is `videorc_preview::words`,
//! Electron's `preview-stage.tsx` byte for byte: "Opening preview…" while
//! the first-frame contract runs, "Preview failed" once it declares its
//! fallback, and the floating window's cards on the Studio page while the
//! layer lives in the Preview window.
//!
//! Linux has its element since S2.3c (`linux.rs`, S0.3's route: the
//! presenter's child above GPUI's drawing, docked or in its own window).
//! Windows has its own since S2.3b (`windows.rs`, route (d)): the CPU ring's
//! frames painted by GPUI itself as an image, docked or in its own window.
//! Linux takes that route too where the window system refuses the child
//! (P143): the Preview's `cpu` half, and the Studio says "Preview runs on
//! the CPU" ([`Preview::runs_on_cpu`]).

#[cfg(target_os = "macos")]
pub(crate) mod floating;
pub(crate) mod frame;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
mod scene;
#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
mod scene_follower;
#[cfg(not(target_os = "macos"))]
mod windows;
// The Library's player paints its recording the way the Windows Preview
// paints the program (gap B5).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use windows::{PreviewImage, WakeGate, render_image};

#[cfg(target_os = "macos")]
use gpui::AppContext;
use gpui::{AnyElement, App, Context, Entity, FontWeight, Window, div, prelude::*, px};
use videorc_kit::{label::static_text_with_id, theme::hsla};
// The video ground and its words are the same in every appearance.
use tokio::sync::watch;
use videorc_app_core::{BackendState, Level, Logger};
use videorc_kit::tokens::DARK as VIDEO;
use videorc_preview::element::Phase;
use videorc_preview::lifecycle::{PermissionStatus, WindowMode};
use videorc_preview::words::{self, PreviewWords};

use crate::screens::first_run::ShellSurface;

#[cfg(not(target_os = "macos"))]
use gpui::canvas;
#[cfg(target_os = "macos")]
use {
    gpui::{
        AsyncApp, Bounds, Pixels, TitlebarOptions, WeakEntity, WindowBounds, WindowHandle,
        WindowKind, WindowOptions, canvas, size,
    },
    std::sync::Arc,
    videorc_preview::LayerRect,
    videorc_preview::bounds::WindowGeometry,
    videorc_preview::element::{ElementConfig, PreviewElement, UiRequest},
    videorc_preview::feed::{FeedConfig, FrameSource},
    videorc_protocol::PreviewSurfaceSource,
};

/// The Studio slot's corner radius in points (`preview-stage.tsx`'s
/// rounded stage). The floating window is square.
pub const SLOT_RADIUS: f64 = 12.0;

/// Why the Scene canvas stays a schematic on X11 (the log's, once): its
/// child window is opaque and on top, with no transparent sibling for the
/// editor's chrome.
#[cfg(target_os = "linux")]
pub const X11_SCHEMATIC_REASON: &str = "the Scene canvas stays a schematic on X11: the preview's \
     child window is opaque and above the window's drawing, with no transparent sibling for the \
     editor's chrome";

/// What the preview needs from the app's core.
pub struct PreviewSetup {
    pub runtime: tokio::runtime::Handle,
    pub backend: watch::Receiver<BackendState>,
    pub logger: Logger,
    /// The Studio, whose scene the preview shows (S3.1b).
    pub studio: std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
}

/// Where the layer is.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    Docked,
    Floating,
}

/// Where each host last laid the video out (the slot, its window's
/// geometry). The layer moving into a host is placed where that host had
/// it, never where the other host did: docked back from the Preview window,
/// the layer kept the window's 960x540 in a 619x348 slot until the main
/// window drew again (>2 s under VideoToolbox output, 2026-11-28).
#[cfg(target_os = "macos")]
#[derive(Debug, Default, Clone, Copy)]
struct HostPlaces {
    docked: Option<(LayerRect, WindowGeometry)>,
    floating: Option<(LayerRect, WindowGeometry)>,
}

#[cfg(target_os = "macos")]
impl HostPlaces {
    fn note(&mut self, host: Host, rect: LayerRect, geometry: WindowGeometry) {
        *self.slot(host) = Some((rect, geometry));
    }

    fn of(&self, host: Host) -> Option<(LayerRect, WindowGeometry)> {
        match host {
            Host::Docked => self.docked,
            Host::Floating => self.floating,
        }
    }

    fn slot(&mut self, host: Host) -> &mut Option<(LayerRect, WindowGeometry)> {
        match host {
            Host::Docked => &mut self.docked,
            Host::Floating => &mut self.floating,
        }
    }
}

/// The macOS half: the element, the docked host and the floating window's.
#[cfg(target_os = "macos")]
struct Native {
    element: PreviewElement,
    docked: macos::HostView,
    floating_view: Option<objc2::rc::Retained<objc2_app_kit::NSView>>,
    host: Host,
    places: HostPlaces,
    /// Docked back and not yet placed by the main window's own draw: when
    /// it was, for the log line that says how long that draw took.
    redocked_at: Option<std::time::Instant>,
}

/// What the Studio's stage reads from the Preview, held by the debug-only
/// `preview-parity-seed` so the parity proof can judge states a working
/// preview passes through too fast, or never reaches on a healthy PC: the
/// startup card, the first-frame wait, a failed Preview, one waiting for a
/// grant, and no native surface. The element keeps running underneath; only
/// the stage's reads are held (never `native_ready`, which decides who
/// commits the scene). Release builds have no seed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParitySeed {
    pub phase: Option<Phase>,
    /// The native surface as the stage sees it (Open preview, the failed card).
    pub native: Option<bool>,
    /// The grant the preview's sources wait for.
    pub permission: Option<PermissionStatus>,
}

#[cfg(debug_assertions)]
static PARITY_SEED: std::sync::Mutex<ParitySeed> = std::sync::Mutex::new(ParitySeed {
    phase: None,
    native: None,
    permission: None,
});

/// Holds the stage's reads (`preview-parity-seed`); the default lets go.
#[cfg(debug_assertions)]
pub fn set_parity_seed(seed: ParitySeed) {
    *PARITY_SEED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = seed;
}

fn parity_seed() -> ParitySeed {
    #[cfg(debug_assertions)]
    {
        *PARITY_SEED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    #[cfg(not(debug_assertions))]
    {
        ParitySeed::default()
    }
}

pub struct Preview {
    phase: Phase,
    mode: WindowMode,
    /// The Studio page is the one showing (the docked slot is on screen).
    docked_shown: bool,
    logger: Logger,
    #[cfg(target_os = "macos")]
    native: Option<Native>,
    #[cfg(target_os = "linux")]
    native: Option<linux::Native>,
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    native: Option<windows::Native>,
    /// Linux without a child (P143): the CPU route Windows uses, GPUI's
    /// image over the CPU ring (`windows.rs`), docked or in its own window.
    #[cfg(target_os = "linux")]
    cpu: Option<windows::Native>,
    #[cfg(target_os = "macos")]
    floating: Option<WindowHandle<floating::FloatingPreview>>,
    /// Pop out was pressed and the window is opening (`Preview::float`).
    #[cfg(target_os = "macos")]
    opening: bool,
    /// The Preview window's `preview-window.json` (P1549, P132), once the
    /// shell hands it over ([`Preview::remember_window`]).
    frame: Option<frame::PreviewFrame>,
    /// The output's size (`captureConfig.video`): the floating window keeps
    /// its aspect, so a vertical preset makes it portrait.
    output: (u32, u32),
    /// Close Preview, or its window closed by hand (P131): no window and no
    /// docked video; the Studio says so and offers both places to open it.
    /// Every platform keeps it (P530, P541: a Preview that failed to start
    /// still has its Open / Close Preview agree).
    closed: bool,
    /// Where a closed Preview opens again: where it was when it closed.
    closed_from: WindowMode,
    /// Linux: the docked slot isn't fully inside its scroll view, so the
    /// child (above the window's drawing, never clipped) hides and the slot
    /// says why (`scrolled-away`). macOS's docked view is clipped by GPUI.
    #[cfg(target_os = "linux")]
    scrolled_away: bool,
    /// The Studio, for the grants the preview's sources wait for (P141).
    studio: Option<std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>>,
    /// The slot each host last laid the video out in, in that window's
    /// points (docked, floating): where `preview-surface-sample` reads.
    smoke_slots: [Option<gpui::Bounds<gpui::Pixels>>; 2],
}

/// Who commits the Studio's scene to the engine. The follower also starts
/// its captures; with the element, `start_scene_captures_at_launch` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneCommitter {
    /// The preview element's feed.
    Element,
    /// The app's scene follower (`follow_scene_without_preview`).
    Follower,
}

/// Where the preview element is in its life, for [`scene_committer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewLife {
    /// The element started.
    Started,
    /// It didn't start, and never will: `Preview::retry` needs an element.
    Failed,
    /// It started and was stopped: only the quit does that
    /// (`Preview::stop`, from `on_app_quit`); the backend stops next.
    /// Only the tests build it: the quit never asks who commits.
    #[cfg_attr(not(test), allow(dead_code))]
    StoppedAtQuit,
}

impl PreviewLife {
    pub fn at_start(element_started: bool) -> Self {
        if element_started {
            Self::Started
        } else {
            Self::Failed
        }
    }
}

/// Who commits the scene, never both (a double commit would start the
/// captures twice) and never neither while the app runs:
/// - a started element commits for the app's life: its feed keeps committing
///   while the Preview is closed or hidden (parked), after a surface loss or
///   a reset, and through the watchdog's fallback;
/// - a failed start leaves it to the follower for the app's life;
/// - after the quit's stop nothing commits (the backend is stopping).
pub fn scene_committer(life: PreviewLife) -> Option<SceneCommitter> {
    match life {
        PreviewLife::Started => Some(SceneCommitter::Element),
        PreviewLife::Failed => Some(SceneCommitter::Follower),
        PreviewLife::StoppedAtQuit => None,
    }
}

/// Windows, when the preview element didn't start ([`scene_committer`]):
/// the Studio's scene is committed and its captures started with no
/// preview element; the captures wait for the first-run workspace.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn follow_scene_without_preview(
    studio: &std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
    runtime: &tokio::runtime::Handle,
    logger: Logger,
    surface: watch::Receiver<ShellSurface>,
) {
    scene_follower::follow(studio, runtime, logger, surface);
}

/// Whether the app starts the scene's captures itself at launch. Smoke and
/// probe runs that drive `preview.screen.start` themselves turn it off, as
/// Electron's renderer reads the same two switches (`runtimeInfo`'s
/// `disableAutoPreview` and `disableAutoSourcePreview`) before its launch
/// `refreshPreview`. Otherwise the Studio's own start supersedes the smoke's
/// (a `preview.screen.start` that answers `starting`).
pub(crate) fn auto_preview_captures_enabled(env: impl Fn(&str) -> Option<String>) -> bool {
    [
        "VIDEORC_DISABLE_AUTO_PREVIEW",
        "VIDEORC_DISABLE_AUTO_SOURCE_PREVIEW",
    ]
    .iter()
    .all(|name| env(name).as_deref() != Some("1"))
}

/// The preview element commits the scene but starts no capture, on every
/// platform (W175). Start its camera and screen once the scene, devices, and
/// workspace are ready, and again on each new backend connection and when
/// the picked camera comes back, as Electron's `refreshPreview` does
/// (`Studio::follow_launch_captures`).
pub fn start_scene_captures_at_launch(
    studio: &std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
    runtime: &tokio::runtime::Handle,
    surface: watch::Receiver<ShellSurface>,
) {
    if !auto_preview_captures_enabled(|name| std::env::var(name).ok()) {
        return;
    }
    let studio = studio.clone();
    runtime.spawn(async move {
        studio
            .follow_launch_captures(surface, |surface| *surface == ShellSurface::Workspace)
            .await;
    });
}

impl Preview {
    #[cfg(test)]
    pub(crate) fn stub_for_test(cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self {
            phase: Phase::Starting,
            mode: WindowMode::Docked,
            docked_shown: true,
            logger: Logger::silent(),
            native: None,
            #[cfg(target_os = "linux")]
            cpu: None,
            #[cfg(target_os = "macos")]
            floating: None,
            #[cfg(target_os = "macos")]
            opening: false,
            frame: None,
            output: (1920, 1080),
            closed: false,
            closed_from: WindowMode::Docked,
            #[cfg(target_os = "linux")]
            scrolled_away: false,
            studio: None,
            smoke_slots: [None, None],
        })
    }

    /// Starts the element in `window` (the main window, where the docked slot
    /// lives). A missing Metal device or a refused native view leaves the
    /// slot saying the preview failed, with the reason in the log, never a
    /// silent downgrade.
    pub fn new(setup: PreviewSetup, window: &mut Window, cx: &mut App) -> Entity<Self> {
        #[cfg(target_os = "macos")]
        {
            Self::new_macos(setup, window, cx)
        }
        #[cfg(target_os = "linux")]
        {
            linux::new(setup, window, cx)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            // The image presenter needs no window handle.
            let _ = window;
            windows::new(setup, cx)
        }
    }

    #[cfg(target_os = "macos")]
    fn new_macos(setup: PreviewSetup, window: &mut Window, cx: &mut App) -> Entity<Self> {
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
        let docked = match macos::HostView::new(window, cx) {
            Ok(docked) => docked,
            Err(error) => {
                logger.log(Level::Error, &format!("[preview] {error}"));
                return cx.new(|_| Self::failed(logger));
            }
        };
        let (requests_tx, mut requests_rx) = tokio::sync::mpsc::unbounded_channel::<UiRequest>();
        let notify: Arc<dyn Fn(UiRequest) + Send + Sync> = Arc::new(move |request| {
            let _ = requests_tx.send(request);
        });
        let config = ElementConfig {
            feed: FeedConfig {
                frame_source: FrameSource::NativeLease,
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
                    &format!("[preview] Native preview is unavailable: {error}"),
                );
                return cx.new(|_| Self::failed(logger));
            }
        };
        if let Err(error) = element.attach(&macos::ViewHost::of(&docked.view)) {
            logger.log(
                Level::Error,
                &format!("[preview] the layer could not join the Studio slot: {error}"),
            );
        }
        if !macos::tune_video_layer(&docked.view, SLOT_RADIUS) {
            logger.log(
                Level::Warn,
                "[preview] no video layer in the Studio slot to fit to it",
            );
        }
        let phase = element.status().phase;
        let mut settings = studio.watch();
        let output = output_size(&settings.borrow());
        cx.new(|cx: &mut Context<Self>| {
            // The floating window follows the output's aspect
            // (`setPreviewWindowAspectRatio`, `use-studio.tsx`).
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while settings.changed().await.is_ok() {
                    let (next, held) = {
                        let snapshot = settings.borrow_and_update();
                        (output_size(&snapshot), check_holds_preview(&snapshot))
                    };
                    if this
                        .update(cx, |preview, cx| {
                            preview.set_output(next, cx);
                            preview.set_check_hold(held);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            // The watchdog's requests for the UI thread (including status phase
            // changes, avoiding a 750 ms wake on steady-state frame-counter ticks).
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Some(request) = requests_rx.recv().await {
                    if this
                        .update(cx, |preview, cx| preview.on_request(request, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            Self {
                phase,
                mode: WindowMode::Docked,
                docked_shown: true,
                logger,
                native: Some(Native {
                    element,
                    docked,
                    floating_view: None,
                    host: Host::Docked,
                    places: HostPlaces::default(),
                    redocked_at: None,
                }),
                floating: None,
                opening: false,
                frame: None,
                output,
                closed: false,
                closed_from: WindowMode::Docked,
                smoke_slots: [None, None],
                studio: Some(words_studio),
            }
        })
    }

    #[cfg(target_os = "macos")]
    fn failed(logger: Logger) -> Self {
        Self {
            phase: Phase::Fallback,
            mode: WindowMode::Docked,
            docked_shown: true,
            logger,
            native: None,
            floating: None,
            opening: false,
            frame: None,
            output: (1920, 1080),
            closed: false,
            closed_from: WindowMode::Docked,
            smoke_slots: [None, None],
            studio: None,
        }
    }

    /// Docked in the Studio, or in its own window.
    pub fn mode(&self) -> WindowMode {
        self.mode
    }

    /// The Scene canvas shows the live picture (X5 `liveCanvasActive`):
    /// the docked layer is here, not in its own window.
    pub fn live_canvas(&self) -> bool {
        self.scene_hosts_docked()
            && self.mode == WindowMode::Docked
            && !self.is_closed()
            && self.native_ready()
    }

    /// Show preview here (P540): a closed Preview opens docked, one in its
    /// own window comes back to the dock.
    pub fn show_docked(&mut self, cx: &mut gpui::Context<Self>) {
        if self.closed {
            self.open_docked(cx);
        } else if self.mode == WindowMode::Floating {
            #[cfg(target_os = "macos")]
            self.dock(cx);
            #[cfg(target_os = "linux")]
            self.dock_linux(cx);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            self.dock_windows(cx);
        }
    }

    /// The Scene page's entry (P532): a closed Preview opens docked there;
    /// one in its own window stays where it is.
    pub fn open_docked_if_closed(&mut self, cx: &mut gpui::Context<Self>) {
        if self.closed {
            self.open_docked(cx);
        }
    }

    /// The layout-only line's action (P530, Electron `openPreviewWindow`):
    /// a closed Preview opens where it was; one in its own window comes to
    /// the front.
    pub fn open_or_show(&mut self, cx: &mut gpui::Context<Self>) {
        if self.closed {
            self.toggle_open(cx);
        } else if self.mode == WindowMode::Floating {
            self.bring_to_front(cx);
        }
    }

    /// The Scene page's canvas hosts the docked preview (X5,
    /// `liveCanvasSupported`): macOS, where GPUI composites the native view
    /// beneath its own drawing and paints the stage's chrome over it; and
    /// Linux on Wayland, where the chrome goes in a subsurface above the
    /// video ([`Self::set_stage_chrome`]). X11's child has no transparent
    /// sibling, so its canvas stays a schematic, by name. Windows paints the
    /// video as a GPUI image in the Studio slot; the Scene canvas doesn't
    /// host it yet.
    pub fn scene_hosts_docked(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            true
        }
        #[cfg(target_os = "linux")]
        {
            self.native
                .as_ref()
                .is_some_and(|native| native.element.chrome_supported())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    /// The Scene editor's chrome over the live video, for a host whose
    /// video sits above the window's drawing (Linux's Wayland subsurface);
    /// `None` takes it down. macOS needs none: GPUI draws over its view.
    pub fn set_stage_chrome(&mut self, scene: Option<videorc_preview::chrome::ChromeScene>) {
        #[cfg(target_os = "linux")]
        if let Some(native) = self.native.as_mut() {
            native.element.set_chrome(scene);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = scene;
    }

    /// The chrome goes in its own surface over the video here (Linux on
    /// Wayland): the stage sends it instead of drawing it.
    pub fn stage_chrome_separate(&self) -> bool {
        cfg!(target_os = "linux") && self.scene_hosts_docked()
    }

    /// The element's phase (Starting, Presenting, Healing, Stalled,
    /// Fallback; Disconnected): the Studio's preview health reads it.
    pub fn phase(&self) -> Phase {
        parity_seed().phase.unwrap_or(self.phase)
    }

    /// The native surface as the Studio's stage sees it: Open preview, the
    /// failed card and the Preview window's door read it.
    fn stage_native(&self) -> bool {
        parity_seed().native.unwrap_or_else(|| self.native_ready())
    }

    /// Retry preview has something to re-arm: the native element started.
    /// (A refused start has none: Retry stays off.)
    pub fn can_retry(&self) -> bool {
        self.stage_native()
    }

    /// Retry preview (P117, P146; Electron's `refreshPreview`): the native
    /// path is rebuilt on the host that holds it (the presenter, the layer
    /// or child, and a fresh backend surface), the Studio's scene is
    /// committed again, and the watchdog starts the first-frame contract
    /// over with a fresh budget and healing ladder. True when it ran.
    pub fn retry(&mut self, cx: &mut Context<Self>) -> bool {
        #[cfg(target_os = "macos")]
        {
            if self.native.is_none() {
                return false;
            }
            self.on_request(UiRequest::ResetNativePath, cx);
            if let Some(native) = self.native.as_mut() {
                native.element.rearm();
            }
            cx.notify();
            true
        }
        #[cfg(target_os = "linux")]
        {
            if self.cpu.is_some() {
                return self.retry_cpu(cx);
            }
            let Some(native) = self.native.as_mut() else {
                return false;
            };
            // The child is rebuilt at its host's next layout, where the
            // window is.
            native.reset_pending = true;
            native.element.rearm();
            cx.notify();
            true
        }
        // No window to wait for: the path is rebuilt now.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.retry_cpu(cx)
        }
    }

    /// P141 `permission-required`: while no frame presents, a selected
    /// screen, window or camera that waits for its grant names it (the
    /// device list says so; Electron's supervisor hears it from the
    /// surface).
    fn permission_words(&self) -> Option<PreviewWords> {
        self.permission_wait().map(words::needs_permission)
    }

    /// The grant the preview's sources wait for while no frame presents,
    /// or none: the status behind "Preview needs permission" (P141), for
    /// the Studio's fix button (P133, `previewPermissionPane`).
    pub fn permission_wait(&self) -> Option<PermissionStatus> {
        if self.phase() == Phase::Presenting {
            return None;
        }
        if let Some(seeded) = parity_seed().permission {
            return Some(seeded);
        }
        let watch = self.studio.as_ref()?.watch();
        let snapshot = watch.borrow();
        let devices = &snapshot.sources.devices.devices;
        let sources = &snapshot.settings.capture.sources;
        let waits = |id: &Option<String>| {
            id.as_deref().is_some_and(|id| {
                devices.iter().any(|device| {
                    device.id == id
                        && device.status == videorc_protocol::DeviceStatus::PermissionRequired
                })
            })
        };
        let screen = waits(&sources.screen_id) || waits(&sources.window_id);
        let camera = waits(&sources.camera_id);
        words::permission_wait(screen, camera)
    }

    /// What the Studio slot says, or nothing while a frame shows there.
    pub fn docked_words(&self) -> Option<PreviewWords> {
        // Closed first: a closed Preview without the native path (a refused
        // start) reads as closed, not as failed.
        if self.is_closed() {
            return Some(words::LIVES_IN_ITS_OWN_WINDOW);
        }
        if !self.stage_native() {
            return Some(words::FAILED);
        }
        #[cfg(target_os = "linux")]
        if self.mode == WindowMode::Docked
            && self.scrolled_away
            && let Some(hidden) =
                words::dock_hidden(videorc_preview::lifecycle::DockHiddenReason::ScrolledAway)
        {
            return Some(hidden);
        }
        if let Some(waiting) = self.permission_words() {
            return Some(waiting);
        }
        match self.mode {
            WindowMode::Floating => Some(words::away(self.phase())),
            WindowMode::Docked => words::phase(self.phase()),
        }
    }

    /// The stage's words that its picture must not cover: a failure (see
    /// `failure_beats_picture`) or a source waiting for its grant, which no
    /// held frame answers; and in a debug build a parity seed's words, which
    /// the running picture would otherwise hide from the proof. Opening and
    /// healing words stay under the picture, so a held frame shows while the
    /// preview comes back.
    #[cfg(not(target_os = "macos"))]
    fn words_beat_picture(&self) -> bool {
        self.docked_words().is_some()
            && (failure_beats_picture(self.phase())
                || self.permission_words().is_some()
                || parity_seed() != ParitySeed::default())
    }

    /// A parity seed changed what the stage reads: Linux's child above the
    /// slot hides or shows again by it (Windows' image follows the draw).
    /// Only the debug build's `preview-parity-seed` calls it.
    #[cfg(debug_assertions)]
    pub fn parity_seed_changed(&mut self) {
        #[cfg(target_os = "linux")]
        self.apply_linux_visibility();
    }

    /// What the Preview window says over its video while no frame shows
    /// there (opening, failed or stalled), or nothing.
    pub(crate) fn floating_words(&self) -> Option<PreviewWords> {
        self.permission_words()
            .or_else(|| words::phase(self.phase()))
    }

    /// A started preview element commits the Studio's scene; its captures
    /// start separately at launch. If the element failed to start, the
    /// Windows scene follower handles both.
    pub fn element_started(&self) -> bool {
        self.native_ready()
    }

    fn native_ready(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.cpu.is_some() {
            return true;
        }
        self.native.is_some()
    }

    /// Linux's Preview runs on the CPU route (P143): the window system took
    /// no child, so GPUI draws the video, and the Studio says so. False
    /// everywhere else: Windows' CPU route is its normal one.
    pub fn runs_on_cpu(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.cpu.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Route (d)'s half (`windows.rs`): Windows' only one, Linux's without
    /// a child (P143).
    #[cfg(not(target_os = "macos"))]
    fn cpu_native(&self) -> Option<&windows::Native> {
        #[cfg(target_os = "linux")]
        {
            self.cpu.as_ref()
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.native.as_ref()
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn cpu_slot(&mut self) -> &mut Option<windows::Native> {
        #[cfg(target_os = "linux")]
        {
            &mut self.cpu
        }
        #[cfg(not(target_os = "linux"))]
        {
            &mut self.native
        }
    }

    /// The running element, on whichever route.
    fn element(&self) -> Option<&videorc_preview::element::PreviewElement> {
        #[cfg(target_os = "linux")]
        if let Some(cpu) = self.cpu.as_ref() {
            return Some(&cpu.element);
        }
        self.native.as_ref().map(|native| &native.element)
    }

    fn element_mut(&mut self) -> Option<&mut videorc_preview::element::PreviewElement> {
        #[cfg(target_os = "linux")]
        if let Some(cpu) = self.cpu.as_mut() {
            return Some(&mut cpu.element);
        }
        self.native.as_mut().map(|native| &mut native.element)
    }

    /// The smoke driver's view of the preview (`inspect-native-preview-runtime`,
    /// `preview-window-state`): where it is, its phase, and what it says.
    /// The smokes' `preview-window-os-close` on Wayland, where no client can
    /// press its own close button: the Preview's own should-close handler
    /// runs (the floating window's close path), which the caller follows with
    /// the window's removal, exactly what GPUI does when that handler answers
    /// true.
    #[cfg(target_os = "linux")]
    pub fn smoke_close_floating(&mut self, cx: &mut Context<Self>) {
        self.floating_closed_linux(cx);
    }

    pub fn smoke_state(&self) -> serde_json::Value {
        #[cfg(target_os = "macos")]
        let floating_open = self.floating.is_some();
        #[cfg(not(target_os = "macos"))]
        let floating_open = self.floating_window().is_some();
        // Electron's `nativeOwnsPlacement`: the native surface is placed by
        // the app itself, in the layout pass, never from a renderer's report.
        let native_owns_placement = self.native_ready();
        serde_json::json!({
            "mode": self.mode.as_str(),
            "nativeOwnsPlacement": native_owns_placement,
            "phase": self.phase().as_str(),
            "nativeReady": self.native_ready(),
            "dockedShown": self.docked_shown,
            "canFloat": self.can_float(),
            "floatingOpen": floating_open,
            "closed": self.is_closed(),
            "sceneHostsDocked": self.scene_hosts_docked(),
            "words": self.docked_words().map(|words| serde_json::json!({
                "title": words.title,
                "detail": words.detail,
            })),
        })
    }

    /// The slot the video is laid out in where the preview shows now (the
    /// main window's while docked, its own window's while floating), in that
    /// window's points; `None` before it was laid out.
    pub fn smoke_slot(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        match self.mode {
            WindowMode::Docked => self.smoke_slots[0],
            WindowMode::Floating => self.smoke_slots[1],
        }
    }

    /// The program canvas the frames are drawn at (the recording video's
    /// size): the layer contain-fits it into the slot.
    pub fn smoke_canvas(&self) -> Option<(u32, u32)> {
        // The frames' own size when one has drawn; the Studio's video
        // settings before that.
        if let Some(element) = self.element() {
            let telemetry = element.telemetry();
            if telemetry.frame_width > 0 && telemetry.frame_height > 0 {
                return Some((telemetry.frame_width, telemetry.frame_height));
            }
        }
        let studio = self.studio.as_ref()?;
        let video = videorc_app_core::livestream::plan::recording_video(
            &studio.snapshot().settings.capture_doc,
        );
        (video.width > 0 && video.height > 0).then_some((video.width, video.height))
    }

    /// The same feed that owns the GPUI layer drains its backend queue.
    /// Unlike Electron, GPUI already places its own layer; these host commands
    /// are consumed by the feed, never applied to a second window host.
    pub fn smoke_drain_host_commands(
        &self,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<Vec<serde_json::Value>, String>>, String>
    {
        self.element()
            .map(|element| element.drain_host_commands())
            .ok_or_else(|| "The GPUI native preview is not running.".to_string())
    }

    /// `native-preview-surface-status` (Electron's `nativePreviewSurfaceStatus`):
    /// what the element presents, read live from its feed (the status the
    /// log reads refreshes only every 750 ms). `presentedFrameId` advances
    /// with every frame the layer shows.
    pub fn smoke_surface_status(&self) -> serde_json::Value {
        if let Some(element) = self.element() {
            let telemetry = element.telemetry();
            let status = element.status();
            // The surface bounds last sent the backend: where it is on the
            // screen (top-left points), its scale, and whether it shows.
            let sent = element
                .last_bounds()
                .and_then(|bounds| serde_json::to_value(bounds).ok());
            let on_screen = |key: &str| sent.as_ref().and_then(|sent| sent.get(key)).cloned();
            #[cfg(target_os = "macos")]
            let transport = serde_json::json!("native-surface");
            #[cfg(target_os = "linux")]
            let transport = serde_json::json!(telemetry.surface_transport);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let transport = serde_json::json!("cpu-shared-memory");
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let backing = serde_json::json!(telemetry.surface_backing);
            // What paints the frames: the CPU reader's sink (the GPUI image),
            // the presenter's own before the reader names it.
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let backing = serde_json::json!(
                telemetry
                    .cpu_backing
                    .unwrap_or_else(|| element.image_presenter().backing().protocol())
            );
            return serde_json::json!({
                "transport": transport,
                "backing": backing,
                // Electron's surface states: `live` while frames present (the
                // smokes wait for it), else the element's phase.
                "state": if status.phase == videorc_preview::element::Phase::Presenting {
                    "live"
                } else {
                    status.phase.as_str()
                },
                "phase": status.phase.as_str(),
                // The slot in its window's points, with Electron's surface
                // keys from the bounds sent: `screenX`/`screenY`,
                // `scaleFactor`, `visible`.
                "bounds": self.smoke_slot().map(|slot| serde_json::json!({
                    "x": f32::from(slot.origin.x),
                    "y": f32::from(slot.origin.y),
                    "width": f32::from(slot.size.width),
                    "height": f32::from(slot.size.height),
                    "screenX": on_screen("screenX"),
                    "screenY": on_screen("screenY"),
                    "scaleFactor": on_screen("scaleFactor"),
                    "visible": on_screen("visible"),
                })),
                "presentedFrameId": telemetry.presented_frame_id,
                "presented": telemetry.presented,
                "framesRendered": telemetry.frames_rendered,
                "frameWidth": telemetry.frame_width,
                "frameHeight": telemetry.frame_height,
                "presentedSceneRevision": telemetry.presented_scene_revision,
                // Electron's cadence keys: frames committed per second and
                // the commit interval's p95/p99 over the telemetry window.
                "presentFps": telemetry.present_fps(),
                "intervalP95Ms": telemetry.commit_interval().p95,
                "intervalP99Ms": telemetry.commit_interval().p99,
                // Why frames didn't show, counted (pump diagnostics).
                "skipped": telemetry.skipped,
                "refused": telemetry.refused,
                "dropped": telemetry.dropped,
                // The surface bounds the element last sent the backend.
                "lastBounds": element.last_bounds()
                    .and_then(|bounds| serde_json::to_value(bounds).ok()),
                "message": status.reason.or(telemetry.surface_message),
                // The window probe's geometry oracle: the rect the app set on
                // the layer, the one Core Animation displays, and the slot it
                // was laid out in (window points).
                "layerFrame": element.frame().map(rect_json),
                "displayedFrame": element.displayed_frame().map(rect_json),
                "slot": self.smoke_slot().map(|slot| {
                    serde_json::json!({
                        "x": f32::from(slot.origin.x),
                        "y": f32::from(slot.origin.y),
                        "width": f32::from(slot.size.width),
                        "height": f32::from(slot.size.height),
                    })
                }),
            });
        }
        serde_json::json!({
            "transport": null,
            "state": self.phase.as_str(),
            "presentedFrameId": null,
            "message": "This platform's GPUI preview has no native surface to report yet.",
        })
    }

    /// The Preview's own window while it is open, for the driver.
    pub fn floating_window(&self) -> Option<gpui::AnyWindowHandle> {
        #[cfg(target_os = "macos")]
        return self.floating.map(Into::into);
        #[cfg(target_os = "linux")]
        if let Some(cpu) = self.cpu.as_ref() {
            return cpu.floating.map(Into::into);
        }
        #[cfg(not(target_os = "macos"))]
        return self
            .native
            .as_ref()
            .and_then(|native| native.floating)
            .map(Into::into);
    }

    /// Whether the Preview can open in its own window here.
    pub fn can_float(&self) -> bool {
        self.stage_native()
    }

    /// Closed (P131): neither docked nor in its own window.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Close Preview (P131): the Preview window closes and the Preview stays
    /// closed, as Electron's `closePreviewWindow`.
    #[cfg(target_os = "macos")]
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.floating.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.set_closed(cx);
    }

    /// Close Preview off macOS (P541): Linux's child, or Windows's image,
    /// goes home from its own window and hides, saving `open: false` while
    /// preserving the remembered mode.
    #[cfg(not(target_os = "macos"))]
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.closed_from = self.mode;
        if let Some(handle) = self
            .native
            .as_mut()
            .and_then(|native| native.floating.take())
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        // P143: the CPU route's own window.
        #[cfg(target_os = "linux")]
        if let Some(handle) = self.cpu.as_mut().and_then(|cpu| cpu.floating.take()) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        #[cfg(target_os = "linux")]
        self.return_to_dock_linux();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.return_to_dock_windows();
        self.closed = true;
        #[cfg(target_os = "linux")]
        self.apply_linux_visibility();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.apply_windows_visibility();
        if let Some(frame) = &self.frame {
            frame.closed();
        }
        self.logger
            .log(Level::Info, "[preview] the Preview is closed");
        cx.notify();
    }

    /// Window → Preview, ⌘P and the palette's Open/Close Preview (P1506,
    /// P541, Electron's `togglePreviewWindow`): an open Preview closes
    /// where it is; a closed one opens where it was.
    pub fn toggle_open(&mut self, cx: &mut Context<Self>) {
        if !self.closed {
            self.close(cx);
        } else if self.closed_from == WindowMode::Floating && self.can_float() {
            self.open_floating(cx);
        } else {
            self.open_docked(cx);
        }
    }

    /// Show here, from closed, off macOS: the Preview docks in the Studio.
    #[cfg(not(target_os = "macos"))]
    pub fn open_docked(&mut self, cx: &mut Context<Self>) {
        self.closed = false;
        if self.mode == WindowMode::Floating {
            #[cfg(target_os = "linux")]
            self.dock_linux(cx);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            self.dock_windows(cx);
        } else if let Some(frame) = &self.frame {
            frame.docked();
        }
        #[cfg(target_os = "linux")]
        self.apply_linux_visibility();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.apply_windows_visibility();
        cx.notify();
    }

    /// Open in its own window, from closed, off macOS.
    #[cfg(not(target_os = "macos"))]
    pub fn open_floating(&mut self, cx: &mut Context<Self>) {
        self.closed = false;
        #[cfg(target_os = "linux")]
        {
            self.apply_linux_visibility();
            if self.mode == WindowMode::Docked {
                self.float_linux(cx);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.apply_windows_visibility();
            if self.mode == WindowMode::Docked {
                self.float_windows(cx);
            }
        }
        cx.notify();
    }

    /// Bring to front off macOS: the Preview window comes up.
    #[cfg(not(target_os = "macos"))]
    pub fn bring_to_front(&self, cx: &mut Context<Self>) {
        if let Some(handle) = self.floating_window() {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    /// Show here, from closed: the Preview docks in the Studio.
    #[cfg(target_os = "macos")]
    pub fn open_docked(&mut self, cx: &mut Context<Self>) {
        self.closed = false;
        if self.mode == WindowMode::Floating {
            self.dock(cx);
        } else {
            if let Some(frame) = &self.frame {
                frame.docked();
            }
            self.apply_visibility();
            cx.notify();
        }
    }

    /// Open in its own window, from closed.
    #[cfg(target_os = "macos")]
    pub fn open_floating(&mut self, cx: &mut Context<Self>) {
        self.closed = false;
        self.apply_visibility();
        self.float(cx);
        cx.notify();
    }

    /// The layer back in the Studio's host, hidden, and the closed state
    /// saved.
    #[cfg(target_os = "macos")]
    fn set_closed(&mut self, cx: &mut Context<Self>) {
        self.closed_from = self.mode;
        self.return_to_dock();
        self.closed = true;
        self.apply_visibility();
        if let Some(frame) = &self.frame {
            frame.closed();
        }
        self.logger
            .log(Level::Info, "[preview] the Preview is closed");
        cx.notify();
    }

    /// The Preview window's remembered frame, mode and Keep on top.
    pub fn remember_window(&mut self, frame: frame::PreviewFrame) {
        self.frame = Some(frame);
    }

    /// `restorePreviewWindowOnLaunch` (P1549): a Preview left floating
    /// floats again, once the workspace shows.
    pub fn restore_at_launch(&mut self, cx: &mut Context<Self>) {
        if self.mode == WindowMode::Docked
            && self
                .frame
                .as_ref()
                .is_some_and(frame::PreviewFrame::floats_at_launch)
        {
            #[cfg(target_os = "macos")]
            self.float(cx);
            #[cfg(target_os = "linux")]
            self.float_linux(cx);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            self.float_windows(cx);
        } else if self
            .frame
            .as_ref()
            .is_some_and(frame::PreviewFrame::closed_at_launch)
        {
            // Left closed: the Studio shows it closed.
            self.closed = true;
            self.closed_from = if self
                .frame
                .as_ref()
                .is_some_and(frame::PreviewFrame::reopens_floating)
            {
                WindowMode::Floating
            } else {
                WindowMode::Docked
            };
            #[cfg(target_os = "macos")]
            self.apply_visibility();
            #[cfg(target_os = "linux")]
            self.apply_linux_visibility();
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            self.apply_windows_visibility();
            cx.notify();
        }
    }

    /// The mode a closed Preview opens in again (`previewWindow.mode` while
    /// closed): the Preview shortcut's keys ride on that button (P125/P126).
    /// Every platform: [`Self::toggle_open`] reads the same field.
    pub fn reopens_floating(&self) -> bool {
        self.closed_from == WindowMode::Floating
    }

    /// Keep on top of other apps (P132), off unless turned on.
    pub fn keep_on_top(&self) -> bool {
        self.frame
            .as_ref()
            .is_some_and(frame::PreviewFrame::always_on_top)
    }

    /// Turns Keep on top on or off: saved, and applied to the open window.
    pub fn set_keep_on_top(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(frame) = &self.frame {
            frame.set_always_on_top(on);
        }
        #[cfg(target_os = "macos")]
        let handle = self.floating;
        #[cfg(not(target_os = "macos"))]
        let handle = self.floating_window();
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| {
                if let Err(error) = crate::platform::current().set_keep_on_top(window, on) {
                    self.logger.log(
                        Level::Warn,
                        &format!("[preview] Keep on top didn't change: {error}"),
                    );
                }
            });
        }
        cx.notify();
    }

    /// Bring to front (P130): the Preview window comes up.
    #[cfg(target_os = "macos")]
    pub fn bring_to_front(&self, cx: &mut Context<Self>) {
        if let Some(handle) = self.floating {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    /// While a performance check holds the Preview's last picture the
    /// watchdog stands down (Electron's first-frame contract skips judging
    /// under `previewHold`), so the held picture is never "healed".
    pub(super) fn set_check_hold(&mut self, held: bool) {
        if let Some(element) = self.element_mut() {
            element.set_held_by_check(held);
        }
    }

    /// The shell says whether the Studio page shows: a slot that is not on
    /// screen presents nothing (the surface's record says `visible: false`).
    pub fn set_docked_shown(&mut self, shown: bool) {
        if self.docked_shown == shown {
            return;
        }
        self.docked_shown = shown;
        #[cfg(target_os = "macos")]
        self.apply_visibility();
        #[cfg(target_os = "linux")]
        {
            if !shown {
                self.clear_docked_dialog_cover();
            }
            self.apply_linux_visibility();
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.apply_windows_visibility();
    }

    /// Audit U20: the Studio's empty state stands over the docked slot. GPUI
    /// draws it over the slot's video on macOS and the CPU routes; Linux's
    /// child sits above the window's drawing, so its picture is covered
    /// while the empty state shows.
    pub fn set_empty_cover(&mut self, on: bool) {
        #[cfg(target_os = "linux")]
        self.set_linux_empty_cover(on);
        #[cfg(not(target_os = "linux"))]
        let _ = on;
    }

    /// The docked slot, for the Studio page and Scene canvas: the video where
    /// the layer shows, and the words while no frame does. `corner_ground` is
    /// the opaque colour around the slot's rounded corners so macOS's square
    /// `NativeView` cutout never exposes the black window backing outside
    /// [`SLOT_RADIUS`].
    pub fn docked_slot(
        entity: &Entity<Self>,
        corner_ground: videorc_kit::tokens::Color,
        cx: &App,
    ) -> AnyElement {
        #[cfg(not(target_os = "macos"))]
        let _ = corner_ground;
        let preview = entity.read(cx);
        let mut slot = div()
            .relative()
            .size_full()
            .rounded(px(SLOT_RADIUS as f32))
            .bg(hsla(VIDEO.video_ground))
            .overflow_hidden();
        #[cfg(target_os = "macos")]
        if preview.mode == WindowMode::Docked
            && let Some(native) = preview.native.as_ref()
        {
            let weak = entity.downgrade();
            if docked_native_shown(preview.mode, preview.closed) {
                slot = slot
                    .child(native.docked.native.clone())
                    .child(docked_corner_mask(corner_ground, SLOT_RADIUS as f32));
            }
            slot = slot.child(
                canvas(
                    move |bounds, window, cx| {
                        let geometry = macos::geometry_of(window, bounds, cx);
                        let _ = weak.update(cx, |preview, _| {
                            preview.place(Host::Docked, bounds, geometry)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }
        // Linux: the presenter's child follows the slot in window points;
        // a pending reset-native-path rebuilds it here, where the window is.
        #[cfg(target_os = "linux")]
        if preview.mode == WindowMode::Docked && preview.native.is_some() {
            let weak = entity.downgrade();
            slot = slot.child(
                canvas(
                    move |bounds, window, cx| {
                        let geometry = linux::geometry_of(window, bounds, cx);
                        // A scroll view clips the slot: the child hides
                        // until the slot is fully in view.
                        let away = !linux::fully_inside(window.content_mask().bounds, bounds);
                        let _ = weak.update(cx, |preview, cx| {
                            preview.set_scrolled_away(away, cx);
                            // Above the window's drawing, the child hides
                            // under a dialog instead (linux.rs).
                            preview.note_docked_cover(window, cx);
                            preview.place_linux(linux::Host::Docked, window, bounds, geometry)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }
        // Windows, and Linux's CPU route (P143): the slot's canvas places the
        // element where the image is painted (no window handle, no reset to
        // wait for).
        #[cfg(not(target_os = "macos"))]
        if preview.mode == WindowMode::Docked && preview.cpu_native().is_some() {
            let weak = entity.downgrade();
            slot = slot.child(
                canvas(
                    move |bounds, window, cx| {
                        let geometry = windows::geometry_of(window, bounds, cx);
                        let _ = weak.update(cx, |preview, _| {
                            preview.place_windows(windows::Host::Docked, bounds, geometry)
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }
        #[cfg(not(target_os = "macos"))]
        let words_beat_picture = preview.words_beat_picture();
        if let Some(words) = preview.docked_words() {
            slot = slot.child(words_card(words));
        }
        // Windows, and Linux's CPU route: the image over the words, so they
        // show only while no frame does (as Linux's child above them), but
        // never over a failure or a permission wait (`words_beat_picture`).
        // GPUI draws dialogs over it and its scroll view clips it.
        #[cfg(not(target_os = "macos"))]
        if preview.mode == WindowMode::Docked
            && !preview.closed
            && !words_beat_picture
            && let Some(native) = preview.cpu_native()
        {
            slot = slot.child(native.image.clone());
        }
        slot.into_any_element()
    }

    /// Opens the Preview in its own window, or docks it back.
    pub fn toggle_floating(&mut self, cx: &mut gpui::Context<Self>) {
        // Closed, it opens in its own window.
        if self.closed {
            self.open_floating(cx);
            return;
        }
        #[cfg(target_os = "macos")]
        match self.mode {
            WindowMode::Docked => self.float(cx),
            WindowMode::Floating => self.dock(cx),
        }
        #[cfg(target_os = "linux")]
        match self.mode {
            WindowMode::Docked => self.float_linux(cx),
            WindowMode::Floating => self.dock_linux(cx),
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        match self.mode {
            WindowMode::Docked => self.float_windows(cx),
            WindowMode::Floating => self.dock_windows(cx),
        }
    }

    /// Stops the feed (lease released, surface destroyed), the watchdog and
    /// the presenter; the floating window closes. Before the backend stops.
    pub fn stop(&mut self, cx: &mut gpui::Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            if let Some(handle) = self.floating.take() {
                // Quitting while floating: the next launch floats it again.
                if let Some(frame) = &self.frame {
                    frame.quitting();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
            if let Some(native) = self.native.take() {
                native.element.stop();
                self.logger.log(Level::Info, "[preview] stopped");
            }
        }
        #[cfg(target_os = "linux")]
        self.stop_linux(cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.stop_windows(cx);
    }

    // --- macOS: placing, moving and healing the layer ---

    /// A slot laid out: the layer follows in the same pass (top-left points
    /// inside its host view), and the surface's record gets the slot's
    /// place on the screen.
    #[cfg(target_os = "macos")]
    pub(crate) fn place(&mut self, host: Host, slot: Bounds<Pixels>, geometry: WindowGeometry) {
        self.smoke_slots[match host {
            Host::Docked => 0,
            Host::Floating => 1,
        }] = Some(slot);
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let rect = LayerRect {
            x: 0.0,
            y: 0.0,
            width: f64::from(slot.size.width),
            height: f64::from(slot.size.height),
        };
        native.places.note(host, rect, geometry);
        if native.host != host {
            return;
        }
        if host == Host::Docked
            && let Some(at) = native.redocked_at.take()
        {
            self.logger.log(
                Level::Info,
                &format!(
                    "[preview] the docked slot placed the layer {}x{} {} ms after docking",
                    rect.width.round(),
                    rect.height.round(),
                    at.elapsed().as_millis()
                ),
            );
        }
        native.element.place(rect, geometry);
    }

    #[cfg(target_os = "macos")]
    fn apply_visibility(&mut self) {
        let visible = !self.closed && (self.mode == WindowMode::Floating || self.docked_shown);
        if let Some(native) = self.native.as_mut() {
            native.element.set_visible(visible);
            // A closed Preview presents nothing and the backend renders no
            // preview frames (Electron destroys its host on close).
            native.element.park(self.closed);
            // Beyond Electron (which kept the surface of a Preview that is
            // only off screen): with no Preview on screen the feed rests
            // after a short hold, so another page costs no preview frames.
            native.element.rest(!visible);
        }
    }

    /// Moves the layer into `host`'s view, with that host's corners. The
    /// backend's surface is not touched (plan 220 S2.3b).
    #[cfg(target_os = "macos")]
    fn attach_to(&mut self, host: Host) -> bool {
        let Some(native) = self.native.as_mut() else {
            return false;
        };
        let view = match host {
            Host::Docked => native.docked.view.clone(),
            Host::Floating => match native.floating_view.clone() {
                Some(view) => view,
                None => return false,
            },
        };
        let radius = match host {
            Host::Docked => SLOT_RADIUS,
            Host::Floating => 0.0,
        };
        native.element.set_corner_radius(radius);
        if let Err(error) = native.element.attach(&macos::ViewHost::of(&view)) {
            self.logger.log(
                Level::Error,
                &format!("[preview] the layer could not move: {error}"),
            );
            return false;
        }
        macos::tune_video_layer(&view, radius);
        native.host = host;
        // The layer (and the surface's bounds) keep the other host's rect
        // until this host draws again: place it where this host last had
        // it now, and let that draw correct it.
        if let Some((rect, geometry)) = native.places.of(host) {
            native.element.place(rect, geometry);
        }
        true
    }

    /// Pop out: the window opens once this update has ended. `open_window`
    /// draws the new window before it returns, and that draw's canvas places
    /// the layer through this entity, which is leased while the Studio's
    /// button updates it: opening from here would lease it twice.
    #[cfg(target_os = "macos")]
    fn float(&mut self, cx: &mut Context<Self>) {
        if self.native.is_none() || self.floating.is_some() || self.opening {
            return;
        }
        self.opening = true;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| open_floating(weak, cx));
    }

    /// The Preview window is open (or did not open): its view takes the
    /// layer. Its first draw has already happened, while the layer was still
    /// docked, so its canvas placed nothing; it draws again from here.
    #[cfg(target_os = "macos")]
    fn floated(
        &mut self,
        opened: anyhow::Result<WindowHandle<floating::FloatingPreview>>,
        cx: &mut Context<Self>,
    ) {
        self.opening = false;
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                self.logger.log(
                    Level::Error,
                    &format!("[preview] the Preview window did not open: {error:#}"),
                );
                cx.notify();
                return;
            }
        };
        if self.native.is_none() {
            // Stopped while the window opened (quit): nothing to show in it.
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            return;
        }
        let view = handle.update(cx, |floating, _, _| floating.host_view());
        let hosted = match view {
            Ok(Ok(view)) => Ok(view),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(format!("{error:#}")),
        };
        match hosted {
            Ok(view) => {
                if let Some(native) = self.native.as_mut() {
                    native.floating_view = Some(view);
                }
            }
            Err(error) => self.logger.log(
                Level::Error,
                &format!("[preview] the Preview window cannot host the video: {error}"),
            ),
        }
        self.floating = Some(handle);
        // `applyPreviewWindowAspect` on open: the window takes the output's
        // aspect before it shows.
        self.conform_floating(cx);
        let attached = self.attach_to(Host::Floating);
        if attached {
            self.mode = WindowMode::Floating;
            self.apply_visibility();
            self.logger
                .log(Level::Info, "[preview] the Preview is in its own window");
            // The window opened hidden and draws nothing until it shows
            // (gpui's display link waits for a visible window), so its canvas
            // can't place the layer yet: place it below the 28pt drag strip,
            // where the canvas will place it on its first draw.
            let placed = handle.update(cx, |_, window, cx| {
                let slot = floating::video_slot_bounds(window.viewport_size());
                (slot, macos::geometry_of(window, slot, cx))
            });
            if let Ok((slot, geometry)) = placed {
                self.place(Host::Floating, slot, geometry);
            }
        }
        // The window's canvas places the layer on its next draw.
        let _ = handle.update(cx, |_, window, _| window.refresh());
        self.reveal_floating(handle, attached, cx);
        cx.notify();
    }

    /// Re-places the floating native layer from the window's current viewport
    /// after a programmatic `set_window_frame` + `window.bounds_changed(cx)`.
    #[cfg(target_os = "macos")]
    pub fn sync_floating_bounds(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.floating else {
            return;
        };
        let placed = handle.update(cx, |_, window, cx| {
            let slot = floating::video_slot_bounds(window.viewport_size());
            (slot, macos::geometry_of(window, slot, cx))
        });
        if let Ok((slot, geometry)) = placed {
            self.place(Host::Floating, slot, geometry);
        }
    }

    /// The output's size changed (a vertical preset, a new profile): the
    /// floating window takes its aspect, as Electron's
    /// `preview-window:set-aspect-ratio` does.
    #[cfg(target_os = "macos")]
    fn set_output(&mut self, output: (u32, u32), cx: &mut Context<Self>) {
        if self.output == output {
            return;
        }
        self.output = output;
        self.conform_floating(cx);
    }

    /// `applyPreviewWindowAspect`: conforms the floating window so the video
    /// region below the 28pt drag bar matches the output's aspect
    /// (`conformPreviewWindowToAspect`): the width kept, the height derived,
    /// or the display's height taken and the width derived (a vertical preset
    /// makes a portrait window).
    #[cfg(target_os = "macos")]
    fn conform_floating(&self, cx: &mut Context<Self>) {
        use videorc_app_core::desktop::window_frames::{
            conform_content_to_aspect, preview_min_content_size,
        };
        let Some(handle) = self.floating else {
            return;
        };
        let (width, height) = self.output;
        if width == 0 || height == 0 {
            return;
        }
        let ratio = f64::from(width) / f64::from(height);
        let bar = f64::from(floating::TITLE_BAR_HEIGHT);
        let platform = crate::platform::current();
        let planned = handle.update(cx, |_, window, _| {
            let min = preview_min_content_size(ratio, bar);
            // Under FullSizeContentView (`appears_transparent: true`), the
            // contentView includes the 28pt bar, so AppKit's bar-unaware
            // `setContentAspectRatio` would exclude the bar height on drags;
            // apply only the minimum size (`320x208` for 16:9) here and conform
            // the video area below.
            let locked = platform.lock_content_aspect(window, (0.0, 0.0), min);
            let viewport = window.viewport_size();
            let content = (
                f64::from(f32::from(viewport.width)),
                f64::from(f32::from(viewport.height)),
            );
            let resize = platform.content_room(window).and_then(|room| {
                conform_content_to_aspect(content, ratio, bar, room)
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
                // Outside this update: AppKit tells GPUI the new size at
                // once, which GPUI can't take while it is borrowed.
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

    /// The Preview window shows once the layer has presented a frame in it,
    /// as the docked slot shows its video only from its first frame: never a
    /// black window first (L6, 2026-11-25). A window without the video (no
    /// host view) shows at once with its words; one whose frame doesn't come
    /// shows after [`REVEAL_DEADLINE`] anyway, with "Opening preview…" or the
    /// failure, so a slow or failed Preview is never an invisible one.
    #[cfg(target_os = "macos")]
    fn reveal_floating(
        &self,
        handle: WindowHandle<floating::FloatingPreview>,
        attached: bool,
        cx: &mut Context<Self>,
    ) {
        let from = self
            .native
            .as_ref()
            .filter(|_| attached)
            .map(|native| native.element.telemetry().presented_frame_id);
        let Some(from) = from else {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        };
        let started = std::time::Instant::now();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let presented = this.update(cx, |preview, _| {
                    preview
                        .native
                        .as_ref()
                        .map(|native| native.element.telemetry().presented_frame_id)
                });
                match presented {
                    // The Preview is gone (quit): nothing to show.
                    Err(_) => return,
                    Ok(Some(id)) if id <= from => {}
                    // A frame presented here, or the native path went down.
                    Ok(_) => break,
                }
                if started.elapsed() >= REVEAL_DEADLINE {
                    break;
                }
                cx.background_executor().timer(REVEAL_POLL).await;
            }
            // A window docked or closed meanwhile is gone: the update fails.
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        })
        .detach();
    }

    /// Docks the preview back and closes its window (the Studio's button).
    #[cfg(target_os = "macos")]
    fn dock(&mut self, cx: &mut Context<Self>) {
        self.return_to_dock();
        if let Some(frame) = &self.frame {
            frame.docked();
        }
        if let Some(handle) = self.floating.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        cx.notify();
    }

    /// The user closed the Preview window: the Preview is closed (P131),
    /// as Electron's window `closed` event; the layer waits, hidden, in the
    /// Studio's host.
    #[cfg(target_os = "macos")]
    pub(crate) fn floating_closed(&mut self, cx: &mut Context<Self>) {
        self.floating = None;
        self.set_closed(cx);
    }

    #[cfg(target_os = "macos")]
    fn return_to_dock(&mut self) {
        if self.mode == WindowMode::Docked {
            return;
        }
        self.attach_to(Host::Docked);
        if let Some(native) = self.native.as_mut() {
            native.floating_view = None;
            native.redocked_at = Some(std::time::Instant::now());
        }
        self.mode = WindowMode::Docked;
        self.apply_visibility();
        self.logger
            .log(Level::Info, "[preview] the Preview is docked in the Studio");
    }

    /// The watchdog's UI half: place the layer again (`present-kick`), or
    /// rebuild the presenter and the layer (`reset-native-path`).
    #[cfg(target_os = "macos")]
    fn on_request(&mut self, request: UiRequest, cx: &mut Context<Self>) {
        let Some(native) = self.native.as_mut() else {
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
            UiRequest::ResetNativePath => {
                let (view, radius) = match native.host {
                    Host::Docked => (native.docked.view.clone(), SLOT_RADIUS),
                    Host::Floating => match native.floating_view.clone() {
                        Some(view) => (view, 0.0),
                        None => return,
                    },
                };
                match native
                    .element
                    .reset_native_path(&macos::ViewHost::of(&view))
                {
                    Ok(()) => {
                        macos::tune_video_layer(&view, radius);
                    }
                    Err(error) => self.logger.log(
                        Level::Error,
                        &format!("[preview] reset-native-path failed: {error}"),
                    ),
                }
            }
        }
    }
}

/// The longest the Preview window stays hidden waiting for its first frame.
#[cfg(target_os = "macos")]
const REVEAL_DEADLINE: std::time::Duration = std::time::Duration::from_millis(1000);
/// How often the hidden window looks for that frame (about a display frame).
#[cfg(target_os = "macos")]
const REVEAL_POLL: std::time::Duration = std::time::Duration::from_millis(16);

/// Opens the Preview window, outside any update of the Preview entity (see
/// [`Preview::float`]), and hands it to the Preview.
#[cfg(target_os = "macos")]
fn open_floating(preview: WeakEntity<Preview>, cx: &mut App) {
    let remembered = preview
        .upgrade()
        .and_then(|entity| entity.read(cx).frame.clone());
    let bounds = match &remembered {
        Some(frame) => frame.opening(cx),
        None => gpui::Bounds::centered(
            None,
            size(px(frame::DEFAULT_WIDTH), px(frame::DEFAULT_HEIGHT)),
            cx,
        ),
    };
    let builder = preview.clone();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Preview".into()),
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(
                    px(floating::TRAFFIC_LIGHT_X),
                    px(floating::TRAFFIC_LIGHT_Y),
                )),
            }),
            // A normal window, as Electron's: a panel hides when Videorc
            // goes to the background. Keep on top raises its level.
            kind: WindowKind::Normal,
            window_min_size: Some(size(px(frame::MIN_WIDTH), px(frame::MIN_HEIGHT))),
            // Hidden until the layer has presented in it
            // (`Preview::reveal_floating`): never a black window first.
            show: false,
            ..Default::default()
        },
        move |window, cx| floating::FloatingPreview::build(builder, remembered, window, cx),
    );
    let window = opened.as_ref().ok().copied();
    if preview
        .update(cx, |preview, cx| preview.floated(opened, cx))
        .is_err()
        && let Some(window) = window
    {
        // The Preview went while the window opened (the app is quitting):
        // nothing would dock or close it.
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}

/// A performance check holds the Preview's last picture (plan 212 S2,
/// Electron's `compositor.status.previewHold`): a check this app started,
/// or the backend's check still running, as the Studio's hold label reads it.
fn check_holds_preview(snapshot: &videorc_app_core::StudioSnapshot) -> bool {
    let performance = &snapshot.performance;
    performance.hold
        || performance
            .state
            .as_ref()
            .is_some_and(|state| state.running)
}

/// The output's size (`captureConfig.video`'s width and height).
fn output_size(snapshot: &videorc_app_core::StudioSnapshot) -> (u32, u32) {
    let video = videorc_app_core::livestream::plan::recording_video(&snapshot.settings.capture_doc);
    (video.width, video.height)
}

/// Whether the docked slot mounts the live native view right now: only while
/// docked and open. Painting GPUI's `NativeView` while closed punches a square
/// cutout through the window surface down to the black window backing, leaving
/// black square corners behind the rounded closed card in light theme.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn docked_native_shown(mode: WindowMode, closed: bool) -> bool {
    mode == WindowMode::Docked && !closed
}

/// Covers the four square corner triangles outside `radius` that GPUI's
/// `NativeView` cutout erases on macOS, restoring `ground` cleanly around the
/// rounded video in both themes. Clipped by the slot's `overflow_hidden`, only
/// the four spandrels outside the inner `radius` arc remain visible.
#[cfg(target_os = "macos")]
fn docked_corner_mask(ground: videorc_kit::tokens::Color, radius: f32) -> impl IntoElement {
    div()
        .absolute()
        .top(px(-radius))
        .left(px(-radius))
        .right(px(-radius))
        .bottom(px(-radius))
        .rounded(px(radius * 2.0))
        .border(px(radius))
        .border_color(hsla(ground))
}

/// A slot's words: the title, and the detail when there is one.
fn words_card(words: PreviewWords) -> impl IntoElement {
    let mut card = div()
        .id("preview-words")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .px(px(24.))
        .text_color(hsla(VIDEO.video_ground_foreground))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(static_text_with_id("title", words.title)),
        );
    if !words.detail.is_empty() {
        card = card.child(
            div()
                .text_size(px(12.))
                .text_color(hsla(VIDEO.video_ground_muted))
                .child(static_text_with_id("detail", words.detail)),
        );
    }
    card
}

/// A layer rect for the smoke driver's answers.
fn rect_json(rect: videorc_preview::LayerRect) -> serde_json::Value {
    serde_json::json!({
        "x": rect.x,
        "y": rect.y,
        "width": rect.width,
        "height": rect.height,
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Docked back from the Preview window, the layer goes where the
    /// docked slot last was, never at the window's size.
    #[test]
    fn a_host_is_placed_where_it_last_laid_the_video_out() {
        let geometry = |x: f64| WindowGeometry {
            screen_x: x,
            screen_y: 40.0,
            content_width: 1650.0,
            content_height: 962.0,
            screen_height: 1117.0,
            scale_factor: 2.0,
        };
        let rect = |width: f64, height: f64| LayerRect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let mut places = HostPlaces::default();
        assert!(places.of(Host::Docked).is_none());
        places.note(Host::Docked, rect(619.0, 348.0), geometry(0.0));
        places.note(Host::Floating, rect(960.0, 540.0), geometry(900.0));
        assert_eq!(
            places.of(Host::Docked),
            Some((rect(619.0, 348.0), geometry(0.0)))
        );
        assert_eq!(
            places.of(Host::Floating),
            Some((rect(960.0, 540.0), geometry(900.0)))
        );
        // A later docked draw replaces only the docked slot.
        places.note(Host::Docked, rect(640.0, 360.0), geometry(0.0));
        assert_eq!(
            places.of(Host::Docked).map(|(r, _)| r),
            Some(rect(640.0, 360.0))
        );
        assert_eq!(
            places.of(Host::Floating).map(|(r, _)| r),
            Some(rect(960.0, 540.0))
        );
    }
}

/// A failure the held picture must not hide: a failed start (`Fallback`:
/// Windows still holds a frame from before a disconnect, and Linux's child
/// its last buffer) or a stall (`Stalled`, "Preview failed": frames had
/// presented, then the healing ladder ran out, so the last one sits frozen
/// on the stage).
#[cfg(any(not(target_os = "macos"), test))]
fn failure_beats_picture(phase: Phase) -> bool {
    matches!(phase, Phase::Fallback | Phase::Stalled)
}

#[cfg(test)]
mod failure_beats_picture_tests {
    use super::{Phase, failure_beats_picture};
    use videorc_preview::words;

    #[test]
    fn a_failed_or_stalled_preview_reads_over_its_held_frame() {
        for phase in [Phase::Fallback, Phase::Stalled] {
            assert!(failure_beats_picture(phase), "{phase:?}");
        }
        // "Preview failed" is what a stall says, so the frozen frame must
        // not cover it.
        assert_eq!(words::phase(Phase::Stalled), Some(words::STALLED));
    }

    #[test]
    fn opening_and_healing_words_stay_under_the_held_frame() {
        for phase in [
            Phase::Disconnected,
            Phase::Starting,
            Phase::Presenting,
            Phase::Healing,
        ] {
            assert!(!failure_beats_picture(phase), "{phase:?}");
        }
    }
}

#[cfg(test)]
mod scene_committer_tests {
    use super::{PreviewLife, SceneCommitter, scene_committer};

    #[test]
    fn a_smoke_that_drives_the_preview_turns_the_launch_captures_off() {
        // The Windows native-screen smokes set VIDEORC_DISABLE_AUTO_PREVIEW and
        // start the screen themselves; the Studio's launch start superseded
        // theirs, so `preview.screen.start` answered `starting` on both
        // backends (DXGI and gdigrab) and six local gates failed.
        use super::auto_preview_captures_enabled;
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };

        assert!(auto_preview_captures_enabled(env(&[])));
        assert!(auto_preview_captures_enabled(env(&[(
            "VIDEORC_DISABLE_AUTO_PREVIEW",
            "0"
        )])));
        assert!(!auto_preview_captures_enabled(env(&[(
            "VIDEORC_DISABLE_AUTO_PREVIEW",
            "1"
        )])));
        assert!(!auto_preview_captures_enabled(env(&[(
            "VIDEORC_DISABLE_AUTO_SOURCE_PREVIEW",
            "1"
        )])));
    }

    #[test]
    fn a_started_element_commits_the_scene_and_the_follower_stays_off() {
        assert_eq!(PreviewLife::at_start(true), PreviewLife::Started);
        assert_eq!(
            scene_committer(PreviewLife::Started),
            Some(SceneCommitter::Element)
        );
    }

    /// The fallback Windows CI never exercises: a preview that didn't start.
    #[test]
    fn a_failed_start_leaves_the_scene_to_the_follower() {
        assert_eq!(PreviewLife::at_start(false), PreviewLife::Failed);
        assert_eq!(
            scene_committer(PreviewLife::Failed),
            Some(SceneCommitter::Follower)
        );
    }

    #[test]
    fn an_element_stopped_at_quit_hands_nothing_to_the_follower() {
        assert_eq!(scene_committer(PreviewLife::StoppedAtQuit), None);
    }

    #[test]
    fn docked_native_view_hides_while_closed_or_floating() {
        use super::{WindowMode, docked_native_shown};

        assert!(docked_native_shown(WindowMode::Docked, false));
        assert!(!docked_native_shown(WindowMode::Docked, true));
        assert!(!docked_native_shown(WindowMode::Floating, false));
        assert!(!docked_native_shown(WindowMode::Floating, true));
    }
}

#[cfg(test)]
mod words_card_tests {
    use super::*;
    use gpui::TestAppContext;
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

    struct WaitingPreview;

    impl Render for WaitingPreview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            words_card(PreviewWords {
                title: "Waiting for the first frame…",
                detail: "The camera is starting.",
            })
        }
    }

    #[gpui::test]
    fn preview_placeholder_exposes_both_lines(cx: &mut TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| WaitingPreview);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        for line in ["Waiting for the first frame…", "The camera is starting."] {
            assert_eq!(UiSelector::label(line).find(&tree).unwrap().role, "label");
        }
    }
}

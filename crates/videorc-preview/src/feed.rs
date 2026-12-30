//! The frame feed: the backend's preview surface and the latest-wins lease
//! loop, in the order Electron main and the renderer do it
//! (`native-preview-frame-lease.ts`, `NativePreviewLatestPump`), with the
//! lease policy the S0.2h layer route measured.
//!
//! RPCs and events, in order:
//!
//! 1. Control socket (renderer credential): `backend.ready`, then
//!    `events.setIncluded` keeps `preview.frameReady`, `compositor.status`
//!    and `preview.surface.status`.
//! 2. Lease socket (admin credential: the backend refuses leases to the
//!    renderer role): `backend.ready`, then `events.setIncluded []`.
//! 3. `scene.load_from_capture_config` commits the app's scene; its
//!    revision is the renderer revision the contracts compare against.
//!    S3.1b: the scene is the Studio's ([`SceneFeed`]), committed when the
//!    feed connects and again 250 ms after the Studio's scene changes, and
//!    never while a session holds the scene (`shouldReloadSceneFromCaptureConfig`).
//!    A scene the backend commits on its own (a newer revision, or a new
//!    compositor run: a live source switch, a smoke's direct apply) becomes
//!    the renderer revision too, except while a commit of the feed's own is
//!    on its way (the layout-intent proof Electron waits for), so healing
//!    never overwrites it.
//! 4. `preview.surface.create` with the element's bounds (the one
//!    `PreviewSurfaceBounds`), the target rate and the source; the backend
//!    starts its preview compositor at the bounds' device pixels and
//!    publishes each frame as an IOSurface from a three-slot ring.
//! 5. Every rendered frame arrives as `preview.frameReady`; the newest one
//!    wins (frames that arrived while the loop was busy are skipped, never
//!    queued).
//! 6. For each one: `preview.surface.frame.acquire` on the lease socket
//!    retains that frame's IOSurface, the presenter draws it into the layer
//!    and waits for the GPU, then `preview.surface.frame.release` lets it go.
//!    One lease at a time; the backend releases it if the socket drops.
//! 7. `preview.surface.update_bounds` follows the layer (latest wins, one in
//!    flight) and `preview.surface.present` reports what was presented once
//!    a second, so `preview.surface.status` is truthful (`native-surface` on
//!    a `cametal-layer`, the presented frame id, the cadence).
//! 8. `preview.surface.destroy` on stop.
//!
//! The feed follows the supervisor: it starts when a backend is ready and
//! starts again, with a fresh surface, after a restart or a dropped socket.
//!
//! S2.3c, the texture route: with a [`TextureSink`] set, each leased frame is
//! also imported into the UI's own wgpu device (once per ring slot, as the
//! presenter caches its Metal textures) and handed to the UI thread as a
//! [`TextureFrame`], which binds it to the slot's `Image` and redraws. Both
//! sinks may be on at once (the switch between the routes keeps the old one
//! presenting until the new one has drawn). The texture route releases a
//! frame's lease by the S0.2c.2 "ring" policy: after the UI reports the
//! frame bound and the next `preview.frameReady` arrives (or
//! [`ring_wait`] passes), plus a device wait. That trusts the backend's
//! three-slot ring (slot N is drawn again at N+3) and needs no rendering
//! notifier (`docs/rust-ui/spike-video-comparison.md`).

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use videorc_app_core::client::methods::{
    CompositorStatusGet, PreviewSurfaceCreate, PreviewSurfaceDestroy, PreviewSurfaceUpdateBounds,
    SceneLoadFromCaptureConfig,
};
use videorc_app_core::client::socket::decode_result;
use videorc_app_core::client::{BackendSocket, Method, RpcError, codes};
use videorc_app_core::process::BackendBootstrap;
use videorc_app_core::studio::scene_switch::{
    is_scene_reload_superseded, scene_reload_retry_delay,
};
use videorc_app_core::supervisor::BackendState;
use videorc_app_core::{Level, Logger};
use videorc_protocol::{
    CompositorFrameReady, CompositorStatus, PreviewCpuRingStatus, PreviewSurfaceBounds,
    PreviewSurfaceBoundsParams, PreviewSurfaceCreateParams, PreviewSurfacePresentParams,
    PreviewSurfaceSource, PreviewSurfaceState, PreviewSurfaceStatus, PreviewTransport,
    SceneCommitStatus, SceneConfigParams,
};

use crate::cpu_frames::{CpuFrameSource, CpuRequest, CpuSinks};
#[cfg(target_os = "macos")]
use crate::macos::{ImportOutcome, PresenterClient};
pub use crate::stats::FeedReport;
#[cfg(target_os = "macos")]
use crate::stats::attach_stamps;
use crate::stats::{LayerFrameRecord, LayerRunSummary, Series, percentile};

/// The presenter should answer within this after a frame is handed over
/// (the spike's `BIND_DEADLINE`); a frame that misses it counts as dropped.
/// Its lease is still held until the presenter answers (its GPU work is
/// done) or its thread is gone: elapsed time never lets the backend reuse a
/// surface the presenter may still sample ([`await_layer`]).
const PRESENT_DEADLINE: Duration = Duration::from_millis(250);
/// After a dropped socket or a failed session, before the next try
/// (`ENGINE_RECONNECT_DELAY`).
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// Bounds updates are coalesced to this cadence (Electron's placement
/// writer coalesces the same way).
const BOUNDS_UPDATE_SPACING: Duration = Duration::from_millis(50);
/// `preview.surface.present` cadence.
const PRESENT_REPORT_INTERVAL: Duration = Duration::from_secs(1);
/// The first bounds must arrive from the UI within this; otherwise the
/// surface is created at a default size and resized when they do.
const FIRST_BOUNDS_WAIT: Duration = Duration::from_secs(2);
const SURFACE_RETRY_DELAY: Duration = Duration::from_millis(250);
/// #3016 follow-up: a recreated surface holds presentation until the Studio's
/// scene commits, but not forever. A commit that keeps failing (not a session
/// holding the scene, which presents at once) stops holding after this: six
/// [`SURFACE_RETRY_DELAY`] retries, a few reload cycles
/// ([`SCENE_RELOAD_DELAY`]). The backend's frames then show while the commit
/// keeps retrying, so a recreated native preview never stays blank.
const STARTUP_SCENE_HOLD_LIMIT: Duration = Duration::from_millis(1500);
/// The ring is allocated when the first CPU frame is published.
const FIRST_CPU_RING_POLL: Duration = Duration::from_millis(50);
const COMMIT_WINDOW: usize = 240;
/// The rate reported to Health covers this long. A still screen gets one
/// picture a second, so over the last [`COMMIT_WINDOW`] pictures the gaps of a
/// window swap stayed in the rate for minutes, and Health said "Slow display".
const PRESENT_RATE_WINDOW: Duration = Duration::from_secs(8);
/// The compositor's lowest rate, for a frame that names none.
const LOWEST_TARGET_FPS: u32 = 30;
/// S3.1b: the source-to-present latencies `preview.surface.present`
/// reports, over the last this many frames.
const LATENCY_WINDOW: usize = 240;
/// Health calls the app busy when the picture on screen is older than this, ms.
/// A capture shown again at that age comes from a source that went quiet.
const QUIET_SOURCE_MS: f64 = 150.0;
/// Two ages of one capture differ by the time between them, give or take this,
/// ms, or a tenth of that time: an age leaves out how long the lease's answer
/// was on its way.
const SAME_CAPTURE_MS: f64 = 5.0;
/// S3.1b: the renderer reloads its scene 250 ms after a change
/// (`SCENE_RELOAD_DELAY`).
const SCENE_RELOAD_DELAY: Duration = videorc_app_core::studio::preview_scene::SCENE_RELOAD_DELAY;
/// S3.1b: how long a fresh connection waits for the Studio's scene (its
/// settings load on the same connection) before it creates the surface on
/// the backend's own scene.
const FIRST_SCENE_WAIT: Duration = Duration::from_secs(5);
/// S2.3c: the texture route caches one import per ring slot, as the presenter does.
#[cfg(target_os = "macos")]
const TEXTURE_IMPORT_CACHE_SIZE: usize = 3;

/// S2.3c: how long the texture route waits for the next `preview.frameReady`
/// before releasing a bound frame's lease anyway (the "ring" policy's bound):
/// three frame periods at the target rate, between 50 and 250 ms, so a
/// static scene never holds a lease for long.
pub fn ring_wait(target_fps: u32) -> Duration {
    let period_ms = 1000.0 / f64::from(target_fps.max(1));
    Duration::from_millis((3.0 * period_ms).clamp(50.0, 250.0) as u64)
}

/// S3.1b: the scene the feed commits. The Studio's request
/// (`videorc_app_core::studio::preview_scene::preview_scene_request`):
/// `Some` while a commit may run, `None` while the scene belongs to a
/// session or nothing has loaded; or one fixed scene (the measurement's
/// pinned canvas).
#[derive(Clone)]
pub struct SceneFeed {
    rx: watch::Receiver<Option<SceneConfigParams>>,
    /// Keeps a fixed scene's sender alive (a closed channel would end the
    /// feed's watch).
    _fixed: Option<Arc<watch::Sender<Option<SceneConfigParams>>>>,
    /// S3.1e: the Studio's scene when the Studio's own layout transaction
    /// already committed it, with that commit's number
    /// (`preview_scene_adopted`): taken as committed once, never committed
    /// again (Electron's one-shot `skipNextConfigSceneReloadRef`).
    adopted: Option<watch::Receiver<Option<(u64, SceneConfigParams)>>>,
    /// S3.1e: told each time the feed committed the Studio's scene, so the
    /// Studio confirms the working scene (`loadScene`'s
    /// `persistWorkingVisual`).
    on_committed: Option<SceneCommitted>,
}

/// S3.1e: told after each commit of the Studio's scene.
pub type SceneCommitted = Arc<dyn Fn(&SceneConfigParams) + Send + Sync>;

impl SceneFeed {
    /// One scene, always allowed (the measurement's test pattern).
    pub fn fixed(params: SceneConfigParams) -> Self {
        let (tx, rx) = watch::channel(Some(params));
        Self {
            rx,
            _fixed: Some(Arc::new(tx)),
            adopted: None,
            on_committed: None,
        }
    }

    /// The Studio's scene as it changes.
    pub fn following(rx: watch::Receiver<Option<SceneConfigParams>>) -> Self {
        Self {
            rx,
            _fixed: None,
            adopted: None,
            on_committed: None,
        }
    }

    /// S3.1e: the scene the Studio's transaction committed, adopted when
    /// it is the request.
    pub fn with_adopted(
        mut self,
        adopted: watch::Receiver<Option<(u64, SceneConfigParams)>>,
    ) -> Self {
        self.adopted = Some(adopted);
        self
    }

    /// S3.1e: told after each commit of the Studio's scene.
    pub fn on_committed(mut self, hook: SceneCommitted) -> Self {
        self.on_committed = Some(hook);
        self
    }

    /// The adopted scene now.
    fn adopted_now(&self) -> Option<(u64, SceneConfigParams)> {
        self.adopted.as_ref().and_then(|rx| rx.borrow().clone())
    }

    /// The request now.
    pub fn current(&self) -> Option<SceneConfigParams> {
        self.rx.borrow().clone()
    }
}

/// Plan 220 S4.1d: where the feed's frames come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSource {
    /// The backend's IOSurface, leased per `preview.frameReady` (macOS).
    NativeLease,
    /// Whole BGRA frames in the backend's shared-memory ring
    /// (`preview.cpu.open`; Windows and Linux).
    CpuRing,
}

impl FrameSource {
    /// The platform's own: the IOSurface lease on macOS, the ring elsewhere.
    pub const fn platform_default() -> Self {
        if cfg!(target_os = "macos") {
            Self::NativeLease
        } else {
            Self::CpuRing
        }
    }
}

/// The status words of the CPU route (the backend's `preview.surface.status`
/// message, Health, the slot): the platform's CPU preview, never a native
/// surface (plan 220 PF3).
pub const fn cpu_route_words() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows CPU preview: frames over shared memory, drawn by the app (CPU composition, not a native surface)."
    } else {
        "Linux CPU preview: frames over shared memory, drawn by the app (CPU composition, not a native surface)."
    }
}

/// Plan 220 S4.2c: the words for the backing that shows the CPU frames,
/// and the named reason when it is the fallback (plan 260 P143: Linux's
/// GPUI image where the window system took no child).
pub fn cpu_route_message(
    backing: videorc_protocol::PreviewSurfaceBacking,
    fallback_reason: Option<&str>,
) -> String {
    use videorc_protocol::PreviewSurfaceBacking as Backing;
    let base = match backing {
        Backing::WlShmSubsurface => {
            "Linux CPU preview: frames over shared memory on a Wayland subsurface (wl_shm over the ring; CPU composition, not a native GPU surface)."
        }
        Backing::X11ShmChildWindow => {
            "Linux CPU preview: frames over shared memory in an X11 child window (MIT-SHM over the ring; CPU composition, not a native GPU surface)."
        }
        _ => cpu_route_words(),
    };
    match fallback_reason {
        Some(reason)
            if !matches!(
                backing,
                Backing::WlShmSubsurface | Backing::X11ShmChildWindow
            ) =>
        {
            format!("{base} No child surface: {reason}")
        }
        _ => base.to_string(),
    }
}

/// What the feed is told to show.
#[derive(Clone)]
pub struct FeedConfig {
    /// Plan 220 S4.1d: where the frames come from.
    pub frame_source: FrameSource,
    /// The scene the app commits (`scene.load_from_capture_config`).
    pub scene: SceneFeed,
    /// What the surface says it shows (Electron derives it from the capture
    /// config: window, screen, camera, else synthetic).
    pub source: PreviewSurfaceSource,
    pub target_fps: u32,
    /// Keep every frame's timings for a report (the measurement).
    pub record_stats: bool,
    pub logger: Logger,
}

/// S2.3c: the texture route's sink. The feed imports each leased frame into
/// `device` (the UI's own wgpu device, the one Slint renders with) and calls
/// `deliver` with the imported texture; the UI thread binds it and answers
/// through the frame's `bound` sender.
#[derive(Clone)]
pub struct TextureSink {
    pub device: wgpu::Device,
    /// S4.1d: the CPU route uploads each frame with `Queue::write_texture`.
    pub queue: wgpu::Queue,
    pub deliver: Arc<dyn Fn(TextureFrame) + Send + Sync>,
}

/// One frame on the texture route, on its way to the UI thread.
pub struct TextureFrame {
    pub frame_id: u64,
    pub iosurface_id: u32,
    pub width: u32,
    pub height: u32,
    /// The IOSurface imported on the sink's device (BGRA8, zero copy; cached
    /// per ring slot, so the same texture comes back for the same slot).
    pub texture: wgpu::Texture,
    /// The UI thread fires this once the frame is bound to the slot's
    /// `Image` and a redraw is requested; the lease is released after it and
    /// the ring wait. Dropping it counts the frame as dropped.
    pub bound: oneshot::Sender<Instant>,
}

/// The feed's orders.
pub enum FeedCommand {
    /// The layer moved or the window did: the surface's bounds follow.
    Bounds(PreviewSurfaceBounds),
    /// The presenter to draw into (`None` while the native path is down, or
    /// while the texture route alone shows the preview).
    #[cfg(target_os = "macos")]
    Presenter(Option<PresenterClient>),
    /// S2.3c: the texture route's sink (`None` turns the route off and drops
    /// its imports).
    TextureSink(Option<TextureSink>),
    /// Plan 220 S4.2c: the presenter the CPU ring's frames go to (Linux's
    /// child surface; plan 260 B1: Windows' GPUI image); `None` while the
    /// surface route is off or its child is detached.
    CpuPresenter(Option<crate::CpuPresenterClient>),
    /// Plan 220 S4.2c: why the surface route is not the one showing (the
    /// status names the texture route as the fallback with this reason);
    /// `None` clears it.
    CpuFallbackReason(Option<String>),
    /// `present-kick`: the freshest frame through the normal path again.
    Kick,
    /// `resync-scene`: commit the Studio's scene again; while a session
    /// holds the scene, take the backend's committed one as the app's
    /// (Electron's renderer presents committed compositor truth again).
    ResyncScene,
    /// S3.1b: commit the Studio's scene now (Retry preview, the scene
    /// exercise); the answer is the committed revision, or why not.
    CommitScene(oneshot::Sender<Result<u64, String>>),
    /// S3.1b: the smokes' suspend (true) destroys the surface and presents
    /// nothing until the resume (false) creates it again.
    Suspend(bool),
    /// The Preview is closed (true): the same as the smokes' suspend, for
    /// its own reason, so neither one's resume undoes the other's. Electron
    /// destroys its native host when the Preview closes, so a closed Preview
    /// draws nothing and the backend renders no preview frames; opening it
    /// (false) creates the surface again and the first-frame contract starts
    /// from the top.
    Park(bool),
    /// No Preview is on screen (true): the docked slot's page is away and no
    /// Preview window is open. The surface goes down as for a park, so the
    /// backend renders no preview frames for nobody (idle CPU, plan 260);
    /// recording and streaming have their own legs and never depend on it.
    /// Unlike a park, the element's phase stays (the watchdog treats it as
    /// a hidden page): a Preview that shows again says nothing while its
    /// first frame comes back. Wayland keeps the last picture attached so a
    /// pending frame callback can wake the feed on uncover. The element
    /// sends it after a hold, so a quick page flip never stops the feed.
    Rest(bool),
    /// S3.1b: take the backend's native host commands
    /// (`preview.surface.take_native_host_commands`): the element places
    /// its own layer, so they are read, logged and dropped.
    DrainHostCommands(oneshot::Sender<Result<Vec<Value>, String>>),
    /// S3.1b: the compositor's status now (`compositor.status`), which also
    /// refreshes [`Telemetry::scene`].
    ReadCompositorStatus(oneshot::Sender<Result<CompositorStatus, String>>),
    /// `reset-native-path`'s surface half: destroy and create the surface.
    RecreateSurface,
    /// The run's numbers so far.
    Report(oneshot::Sender<FeedReport>),
    /// Release, destroy, close.
    Stop,
}

/// A frame of the CPU ring. Weak: the ring's reader decides how long the ring
/// stays mapped.
#[derive(Clone)]
pub(crate) struct CpuRingFrame {
    pub(crate) ring: std::sync::Weak<videorc_preview_ring::RingReader>,
    pub(crate) frame_id: u64,
}

impl CpuRingFrame {
    fn held_sequence(&self) -> Option<u64> {
        self.ring.upgrade()?.held_sequence(self.frame_id)
    }
}

impl std::fmt::Debug for CpuRingFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ring frame {}", self.frame_id)
    }
}

/// What the contracts' watchdog and the UI read each tick.
#[derive(Debug, Clone, Default)]
pub struct Telemetry {
    /// The presenter's IOSurface import cache, as of its latest report (None
    /// until the presenter has answered, and always on the CPU route).
    pub import_counters: Option<crate::stats::ImportCounters>,
    /// Both sockets are open.
    pub connected: bool,
    /// A sink is attached: the layer's presenter, the texture route's sink,
    /// or both (the contracts' "native presenting").
    pub presenter_attached: bool,
    /// S2.3c: frames the layer's presenter committed (the texture route's
    /// frames count in `presented` too; the route switch waits on this one).
    pub layer_presented: u64,
    /// Frames the layer's presenter took, shown or hidden: a hidden presenter
    /// only acknowledges a frame, so `layer_presented` waits for something to
    /// show it. What waits for a first frame before showing the presenter
    /// (the Library player) waits on this one.
    pub layer_delivered: u64,
    /// S2.3c: frames bound on the texture route.
    pub texture_frames: u64,
    /// S2.3c: the texture route's sink is set.
    pub texture_route: bool,
    /// `preview.surface.status` says `live`.
    pub surface_live: bool,
    pub surface_message: Option<String>,
    /// What the backend's status says it presents (`native-surface` on a
    /// `cametal-layer` once the first present report lands; the backend
    /// labels a fresh synthetic surface as Electron's proof surface until
    /// then).
    pub surface_transport: Option<PreviewTransport>,
    pub surface_backing: Option<videorc_protocol::PreviewSurfaceBacking>,
    pub renderer_scene_revision: Option<u64>,
    pub compositor_scene_revision: Option<u64>,
    pub compositor_frame_scene_revision: Option<u64>,
    /// The latest frame carried a frame target: an IOSurface id on the
    /// native route, the mapped ring on the CPU route (S4.1d).
    pub metal_target_present: bool,
    /// S4.1d: the feed reads CPU frames over shared memory.
    pub cpu_route: bool,
    /// S4.1d: the CPU ring is mapped and read.
    pub cpu_ring_open: bool,
    pub cpu_ring_generation: u64,
    /// The producer's sequence of the frame presented last.
    pub cpu_last_source_sequence: Option<u64>,
    /// The ring's id of that frame, and the ring: it says how many later
    /// pictures were left out because they look the same.
    pub(crate) cpu_ring_frame: Option<CpuRingFrame>,
    /// Source evidence for the last shown D3D11 read-back frame.
    pub cpu_source_live: Option<bool>,
    /// The most recent frame ID known by the surface before our next CPU report.
    cpu_presentation_id_floor: u64,
    /// S4.1d: the last frame's upload to the UI's bind, ms.
    pub cpu_upload_to_bind_ms: f64,
    /// S4.2c: what shows the CPU frames now (the presenter's surface, or
    /// Slint's image); `None` before the reader has a sink.
    pub cpu_backing: Option<videorc_protocol::PreviewSurfaceBacking>,
    /// S4.2c: the presenter's commit-to-release time of the last frame
    /// (`None` when the server had not released it within the wait).
    pub cpu_present_to_release_ms: Option<f64>,
    /// S4.2c: why the surface route is not showing, when the texture route
    /// is the fallback.
    pub cpu_fallback_reason: Option<String>,
    /// The compositor's `framesRendered` on the latest `preview.frameReady`.
    pub frames_rendered: u64,
    /// The native frame ID or the CPU presenter's monotonic report ID.
    pub presented_frame_id: u64,
    /// Frames presented since the feed started.
    pub presented: u64,
    /// Frame IDs skipped between commits, including frames that were
    /// refused or dropped and never subsequently presented.
    pub skipped: u64,
    /// Acquires the backend answered `null` to: it had moved past that
    /// frame's run or scene revision (normal at start-up and on a scene
    /// change).
    pub refused: u64,
    /// Presents that failed or timed out.
    pub dropped: u64,
    /// The surface's frame size.
    pub frame_width: u32,
    pub frame_height: u32,
    pub last_error: Option<String>,
    /// Feed sessions that failed (the surface or its sockets didn't open):
    /// the watchdog's "Preview failed" while the feed keeps retrying.
    pub failed_sessions: u64,
    /// When the presenter last committed a frame (S2.3b: the placement
    /// authority decays without presents, as Electron's does).
    pub last_commit_at: Option<Instant>,
    /// Every present, a picture shown again too.
    commits: VecDeque<Instant>,
    /// The gaps this presenter answers for, ms: from the first time a picture
    /// was shown to the first time the next one was, less the time the
    /// compositor held the first on purpose. A still screen gets one picture a
    /// second, and Health read that second as "Slow frames". The time comes with
    /// each picture, so a presenter that stalls still shows it.
    own_gaps: VecDeque<f64>,
    /// The picture on screen.
    picture_shown: Option<ShownPicture>,
    /// The pictures of the last [`PRESENT_RATE_WINDOW`].
    rated: VecDeque<RatedPicture>,
    /// The compositor's rate, as its latest frame says.
    target_fps: u32,
    /// S3.1b: a scene commit of the feed's own is on its way: the backend's
    /// scenes are not taken as the app's meanwhile.
    pub scene_commit_in_flight: bool,
    /// S3.1b: the compositor run the app's scene revision belongs to.
    pub scene_run_id: Option<String>,
    /// S3.1b: the scene revision of the frame presented last.
    pub presented_scene_revision: Option<u64>,
    /// S3.1b: the scene as the compositor last reported it.
    pub scene: Option<SceneState>,
    /// S3.1b: the feed's own commits, and the backend's scenes it took.
    pub scene_commits: u64,
    pub scene_adoptions: u64,
    /// S3.1b: the feed's last commit, and when its revision reached the
    /// screen (the proof).
    pub last_scene_commit: Option<SceneCommitRecord>,
    /// S3.1b: the smokes' suspend holds the surface down.
    pub suspended: bool,
    /// The Preview is closed: the surface is down until it opens
    /// ([`FeedCommand::Park`]).
    pub parked: bool,
    /// No Preview is on screen: the surface is down until one shows
    /// ([`FeedCommand::Rest`]). The watchdog stands down, as for
    /// [`Self::hidden_by_host`].
    pub resting: bool,
    /// The host hid the video on purpose (its page is away, or a dialog is
    /// over the slot): the watchdog doesn't judge it until it shows again.
    /// The surface stays up, unlike [`Self::parked`].
    pub hidden_by_host: bool,
    /// A performance check holds the Preview's last picture (plan 212 S2,
    /// Electron's `compositor.status.previewHold`): frames advance on the
    /// check's canvas while nothing new is presented. Not a broken Preview:
    /// the watchdog stands down as for [`Self::hidden_by_host`].
    pub held_by_check: bool,
    /// The host's words cover the layer (a failure card or a permission
    /// wait): the presenter holds each frame without drawing it. Unlike
    /// [`Self::hidden_by_host`] the watchdog keeps judging, from
    /// [`Self::covered_frames`].
    pub covered: bool,
    /// Frames the presenter took and held while [`Self::covered`]: evidence
    /// that the feed is healthy, never a present (`presented_frame_id`
    /// stays what the screen shows).
    pub covered_frames: u64,
    /// S3.1b: the backend's native host commands the feed took.
    pub host_commands_taken: u64,
    /// S3.1b: the backend's latest `preview.surface.status`.
    pub backend_status: Option<PreviewSurfaceStatus>,
    /// S3.1b: source-to-present latency per presented frame, ms.
    latencies: VecDeque<f64>,
    /// When the picture shown last was, and its latency, ms.
    latest_latency: Option<(Instant, f64)>,
    /// How many of the last latencies are one old capture, shown again while
    /// its source is quiet.
    quiet_latencies: usize,
    /// S3.1b: a measurement in progress (`measure-native-preview-surface`).
    measurement: Option<Measurement>,
}

/// S3.1b: the scene the compositor reports (`compositor.status`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneState {
    pub revision: Option<u64>,
    pub frame_revision: Option<u64>,
    pub run_id: Option<String>,
    /// The layout preset's wire name (`screen-camera`, …).
    pub layout_preset: Option<String>,
    /// The layout's camera shape (`rectangle`, `circle`, …).
    pub camera_shape: Option<String>,
    pub sources: Vec<SceneSourceState>,
}

/// One source of [`SceneState`].
#[derive(Debug, Clone, PartialEq)]
pub struct SceneSourceState {
    pub id: String,
    pub kind: String,
    pub visible: bool,
    pub shape: Option<String>,
    pub transform: (f64, f64, f64, f64),
}

impl SceneState {
    pub fn of(status: &CompositorStatus) -> Self {
        let text = |value: Value| value.as_str().map(str::to_string);
        Self {
            revision: status.scene_revision,
            frame_revision: status.frame_scene_revision,
            run_id: status.run_id.clone(),
            layout_preset: status
                .scene_layout
                .as_ref()
                .and_then(|layout| text(serde_json::to_value(&layout.layout_preset).ok()?)),
            camera_shape: status
                .scene_layout
                .as_ref()
                .and_then(|layout| text(serde_json::to_value(&layout.camera_shape).ok()?)),
            sources: status
                .scene_sources
                .iter()
                .map(|source| SceneSourceState {
                    id: source.id.clone(),
                    kind: serde_json::to_value(&source.kind)
                        .ok()
                        .and_then(text)
                        .unwrap_or_default(),
                    visible: source.visible,
                    shape: source
                        .shape
                        .as_ref()
                        .and_then(|shape| text(serde_json::to_value(shape).ok()?)),
                    transform: (
                        source.transform.x,
                        source.transform.y,
                        source.transform.width,
                        source.transform.height,
                    ),
                })
                .collect(),
        }
    }
}

/// S3.1b: the feed's last scene commit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneCommitRecord {
    pub revision: u64,
    pub at: Instant,
    /// When a frame of that revision (or a later one) was first presented.
    pub on_screen_at: Option<Instant>,
}

impl SceneCommitRecord {
    /// Commit to the first frame of it on screen, ms.
    pub fn latency_ms(&self) -> Option<f64> {
        self.on_screen_at
            .map(|at| at.saturating_duration_since(self.at).as_secs_f64() * 1000.0)
    }
}

/// S3.1b: what a measurement window collects.
#[derive(Debug, Clone)]
struct Measurement {
    started_at: Instant,
    commits: Vec<Instant>,
    latencies: Vec<f64>,
    dropped_before: u64,
    skipped_before: u64,
    presented_before: u64,
    frames_rendered_before: u64,
}

/// S3.1b: one measurement window (`measure-native-preview-surface`,
/// `measure-preview-motion`): what the element presented in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasureReport {
    pub seconds: f64,
    pub presented: u64,
    pub measured_fps: Option<f64>,
    pub interval: Series,
    pub interval_jitter_p95_ms: Option<f64>,
    pub input_to_present: Series,
    pub input_to_present_last_ms: Option<f64>,
    pub dropped: u64,
    pub skipped: u64,
    pub frames_rendered: u64,
    pub compositor_frame_lag: u64,
    pub presented_frame_id: u64,
    pub source_pixels_present: bool,
    pub frame_width: u32,
    pub frame_height: u32,
}

#[derive(Debug, Clone, Copy)]
struct ShownPicture {
    picture: u64,
    /// When it was first shown.
    since: Instant,
    /// What the compositor had held by then ([`Telemetry::note_picture`]), as far as
    /// the pictures shown said.
    held_total_ms: Option<u32>,
}

/// A picture for the rate: from the first time the one before it was shown to
/// the first time this one was. The same picture shown again (a resize) is no
/// new one.
#[derive(Debug, Clone, Copy)]
struct RatedPicture {
    at: Instant,
    /// How long the one before it was held on purpose, ms.
    held_ms: f64,
    /// The rest of the time between the two, ms.
    own_ms: f64,
}

impl Telemetry {
    /// `picture` was shown at `at`. The compositor had held pictures for
    /// `held_total_ms` on purpose when it drew this one. A picture of another
    /// source (a Windows recording's own) says nothing, and leaves the total
    /// known so far.
    pub(crate) fn note_picture(&mut self, at: Instant, picture: u64, held_total_ms: Option<u32>) {
        let last = self.picture_shown;
        let last_total_ms = last.and_then(|last| last.held_total_ms);
        let held_total_ms = held_total_ms.or(last_total_ms);
        // The same picture again, after a resize say: no gap ends here.
        if last.is_none_or(|last| last.picture != picture) {
            self.picture_shown = Some(ShownPicture {
                picture,
                since: at,
                held_total_ms,
            });
            if let Some(last) = last {
                // What came on top since the last picture shown, whatever was
                // skipped in between. A lower total is a new backend's, all of it
                // held since then.
                let held_ms = last_total_ms
                    .zip(held_total_ms)
                    .map_or(0, |(before, now)| now.checked_sub(before).unwrap_or(now));
                self.rate_picture(at, last.since, held_ms);
            }
        }
        self.note_shown(at);
    }

    /// A new picture, nothing held.
    #[cfg(test)]
    pub(crate) fn note_commit(&mut self, at: Instant) {
        let picture = self.picture_shown.map_or(0, |last| last.picture + 1);
        self.note_picture(at, picture, None);
    }

    /// What a `preview.frameReady` says of the compositor.
    fn note_frame_ready(&mut self, frame: &CompositorFrameReady) {
        self.frames_rendered = frame.frames_rendered;
        self.target_fps = frame.target_fps;
        self.compositor_scene_revision = frame.scene_revision;
        self.compositor_frame_scene_revision = frame.frame_scene_revision;
        self.metal_target_present = frame.metal_target_iosurface_id.is_some() || self.cpu_ring_open;
    }

    fn rate_picture(&mut self, at: Instant, since: Instant, held_ms: u32) {
        let gap_ms = at.saturating_duration_since(since).as_secs_f64() * 1000.0;
        let held_ms = f64::from(held_ms).min(gap_ms);
        let own_ms = gap_ms - held_ms;
        if self.own_gaps.len() >= COMMIT_WINDOW {
            self.own_gaps.pop_front();
        }
        self.own_gaps.push_back(own_ms);
        self.rated.push_back(RatedPicture {
            at,
            held_ms,
            own_ms,
        });
        while self
            .rated
            .front()
            .is_some_and(|first| at.saturating_duration_since(first.at) >= PRESENT_RATE_WINDOW)
        {
            self.rated.pop_front();
        }
    }

    fn note_shown(&mut self, at: Instant) {
        self.last_commit_at = Some(at);
        if self.commits.len() >= COMMIT_WINDOW {
            self.commits.pop_front();
        }
        self.commits.push_back(at);
        if let Some(measurement) = self.measurement.as_mut() {
            measurement.commits.push(at);
        }
    }

    /// A new surface starts a new rate window. The time no surface was up
    /// (the feed rested while no Preview showed) holds no frame intervals:
    /// kept in the window, a rest of 40 s made a 10 fps Preview read
    /// about 1 fps in the log, the Health page and `previewPresentFps`
    /// (#3113).
    pub(crate) fn restart_commit_window(&mut self) {
        self.commits.clear();
        self.own_gaps.clear();
        self.rated.clear();
        self.picture_shown = None;
    }

    /// S3.1b: one presented frame's source-to-present latency. While a source
    /// is quiet (its window closed, or its capture hung) the same capture is
    /// shown again, a second older each time, and Health says so. Its next
    /// capture ends that: kept, those ages were the P95 of the still window
    /// after it for minutes.
    pub(crate) fn note_latency(&mut self, at: Instant, ms: f64) {
        let again = self.latest_latency.is_some_and(|(last_at, last_ms)| {
            at.checked_duration_since(last_at).is_some_and(|passed| {
                let passed_ms = passed.as_secs_f64() * 1000.0;
                // More than the time passed is no repeat: the app was late.
                (ms - last_ms - passed_ms).abs() <= SAME_CAPTURE_MS.max(passed_ms / 10.0)
            })
        });
        self.latest_latency = Some((at, ms));
        if !again {
            let kept = self.latencies.len().saturating_sub(self.quiet_latencies);
            self.latencies.truncate(kept);
            self.quiet_latencies = 0;
        } else if ms > QUIET_SOURCE_MS {
            self.quiet_latencies += 1;
        }
        if self.latencies.len() >= LATENCY_WINDOW {
            self.latencies.pop_front();
        }
        self.latencies.push_back(ms);
        if let Some(measurement) = self.measurement.as_mut() {
            measurement.latencies.push(ms);
        }
    }

    /// S3.1b: a scene the backend reports (`preview.frameReady` or
    /// `compositor.status`) becomes the app's scene revision when it is
    /// newer, or of another compositor run (a session's compositor, a
    /// restart), unless a commit of the feed's own is on its way. True when
    /// it was taken.
    pub fn note_backend_scene(&mut self, run_id: Option<&str>, revision: Option<u64>) -> bool {
        let Some(revision) = revision else {
            return false;
        };
        if self.scene_commit_in_flight {
            return false;
        }
        let newer = self
            .renderer_scene_revision
            .is_none_or(|current| revision > current);
        let run_changed = run_id.is_some()
            && self.scene_run_id.is_some()
            && self.scene_run_id.as_deref() != run_id;
        if !newer && !run_changed {
            return false;
        }
        if self.renderer_scene_revision == Some(revision) {
            self.scene_run_id = run_id.map(str::to_string);
            return false;
        }
        self.renderer_scene_revision = Some(revision);
        if run_id.is_some() {
            self.scene_run_id = run_id.map(str::to_string);
        }
        self.scene_adoptions += 1;
        true
    }

    /// S3.1b: the feed's own commit landed: its revision is the app's.
    pub fn note_scene_commit(&mut self, commit: &SceneCommitStatus, at: Instant) {
        self.renderer_scene_revision = Some(commit.scene_revision);
        self.compositor_scene_revision = commit.compositor_status.scene_revision;
        self.compositor_frame_scene_revision = commit.compositor_status.frame_scene_revision;
        if commit.compositor_status.run_id.is_some() {
            self.scene_run_id = commit.compositor_status.run_id.clone();
        }
        self.scene = Some(SceneState::of(&commit.compositor_status));
        self.scene_commits += 1;
        self.last_scene_commit = Some(SceneCommitRecord {
            revision: commit.scene_revision,
            at,
            on_screen_at: None,
        });
    }

    /// S3.1b: starts a measurement window.
    pub fn start_measurement(&mut self) {
        self.measurement = Some(Measurement {
            started_at: Instant::now(),
            commits: Vec::new(),
            latencies: Vec::new(),
            dropped_before: self.dropped,
            skipped_before: self.skipped,
            presented_before: self.presented,
            frames_rendered_before: self.frames_rendered,
        });
    }

    /// S3.1b: ends the window and says what it held.
    pub fn finish_measurement(&mut self) -> MeasureReport {
        let Some(measurement) = self.measurement.take() else {
            return MeasureReport::default();
        };
        let seconds = measurement.started_at.elapsed().as_secs_f64();
        let intervals: Vec<f64> = measurement
            .commits
            .iter()
            .zip(measurement.commits.iter().skip(1))
            .map(|(a, b)| b.duration_since(*a).as_secs_f64() * 1000.0)
            .collect();
        let measured_fps = match (measurement.commits.first(), measurement.commits.last()) {
            (Some(first), Some(last)) if measurement.commits.len() > 1 => {
                let span = last.duration_since(*first).as_secs_f64();
                (span > 0.0).then(|| (measurement.commits.len() - 1) as f64 / span)
            }
            _ => None,
        };
        let mean =
            (!intervals.is_empty()).then(|| intervals.iter().sum::<f64>() / intervals.len() as f64);
        let jitters: Vec<f64> = mean
            .map(|mean| intervals.iter().map(|value| (value - mean).abs()).collect())
            .unwrap_or_default();
        MeasureReport {
            seconds,
            presented: self.presented.saturating_sub(measurement.presented_before),
            measured_fps,
            interval: Series::of(&intervals),
            interval_jitter_p95_ms: percentile(&jitters, 95.0),
            input_to_present: Series::of(&measurement.latencies),
            input_to_present_last_ms: measurement.latencies.last().copied(),
            dropped: self.dropped.saturating_sub(measurement.dropped_before),
            skipped: self.skipped.saturating_sub(measurement.skipped_before),
            frames_rendered: self
                .frames_rendered
                .saturating_sub(measurement.frames_rendered_before),
            compositor_frame_lag: self.compositor_frame_lag().unwrap_or_default(),
            presented_frame_id: self.presented_frame_id,
            source_pixels_present: self.source_pixels_present(),
            frame_width: self.frame_width,
            frame_height: self.frame_height,
        }
    }

    /// S3.1b: the source-to-present latencies over the last frames.
    pub fn input_to_present(&self) -> Series {
        let values: Vec<f64> = self.latencies.iter().copied().collect();
        Series::of(&values)
    }

    fn intervals_ms(&self) -> Vec<f64> {
        self.commits
            .iter()
            .zip(self.commits.iter().skip(1))
            .map(|(a, b)| b.duration_since(*a).as_secs_f64() * 1000.0)
            .collect()
    }

    /// Pictures shown on time, per second, over the last
    /// [`PRESENT_RATE_WINDOW`]. A held picture was on time at every tick it was
    /// held for, so that time counts as pictures at the usual gap. Left out
    /// instead, one late picture weighed as much as a second of a still screen.
    fn own_rate(&self) -> Option<f64> {
        let own: Vec<f64> = self.rated.iter().map(|picture| picture.own_ms).collect();
        let held_ms: f64 = self.rated.iter().map(|picture| picture.held_ms).sum();
        // Never counted faster than the compositor draws: the usual gap of a
        // still screen is a few ms when its pictures come a little early.
        let tick_ms = 1000.0 / f64::from(self.target_fps.max(LOWEST_TARGET_FPS));
        let usual_ms = crate::stats::percentile(&own, 50.0)?.max(tick_ms);
        let span_ms = own.iter().sum::<f64>() + held_ms;
        (span_ms > 0.0).then(|| (own.len() as f64 + held_ms / usual_ms) * 1000.0 / span_ms)
    }

    /// Frames per second over the last commits.
    pub fn present_fps(&self) -> Option<f64> {
        let (first, last) = (self.commits.front()?, self.commits.back()?);
        let span = last.duration_since(*first).as_secs_f64();
        (span > 0.0 && self.commits.len() > 1).then(|| (self.commits.len() - 1) as f64 / span)
    }

    pub fn commit_interval(&self) -> Series {
        Series::of(&self.intervals_ms())
    }

    pub(crate) fn note_cpu_frame(
        &mut self,
        source_sequence: u64,
        scene_revision: Option<u64>,
        source_live: Option<bool>,
        new_frame: bool,
    ) {
        self.presented += 1;
        if new_frame {
            // Producer sequences can restart across rings or on hand-off.
            // The backend orders reports by this presenter-owned ID.
            self.presented_frame_id = self
                .presented_frame_id
                .max(self.cpu_presentation_id_floor)
                .saturating_add(1);
        }
        self.cpu_last_source_sequence = Some(source_sequence);
        self.cpu_source_live = source_live;
        self.presented_scene_revision = scene_revision;
    }

    /// A frame the presenter held while covered: the source's health, not a
    /// present.
    pub(crate) fn note_covered_frame(&mut self, source_sequence: u64, source_live: Option<bool>) {
        self.covered_frames += 1;
        self.cpu_last_source_sequence = Some(source_sequence);
        self.cpu_source_live = source_live;
    }

    fn compositor_frame_lag(&self) -> Option<u64> {
        if self.cpu_route {
            // A D3D11 sequence and the idle compositor's count are unrelated.
            if self.cpu_source_live.is_some() {
                return None;
            }
            // A picture the ring's writer left out is on screen already: it
            // looks like this one.
            let held = self
                .cpu_ring_frame
                .as_ref()
                .and_then(CpuRingFrame::held_sequence);
            return self
                .cpu_last_source_sequence
                .map(|sequence| sequence.max(held.unwrap_or(0)))
                .map(|sequence| self.frames_rendered.saturating_sub(sequence));
        }
        Some(self.frames_rendered.saturating_sub(self.presented_frame_id))
    }

    fn source_pixels_present(&self) -> bool {
        if self.cpu_route {
            self.cpu_last_source_sequence.is_some() && self.cpu_source_live != Some(false)
        } else {
            self.presented > 0
        }
    }

    /// `preview.surface.present`'s params from the telemetry.
    pub fn present_params(&self) -> PreviewSurfacePresentParams {
        let gaps: Vec<f64> = self.own_gaps.iter().copied().collect();
        let interval = Series::of(&gaps);
        let latency = self.input_to_present();
        let whole = |value: Option<f64>| value.map(|ms| ms.round().max(0.0) as u64);
        let (transport, backing, message) = if self.cpu_route {
            let backing = self
                .cpu_backing
                .unwrap_or(videorc_protocol::PreviewSurfaceBacking::GpuiImage);
            (
                PreviewTransport::CpuSharedMemory,
                backing,
                Some(cpu_route_message(
                    backing,
                    self.cpu_fallback_reason.as_deref(),
                )),
            )
        } else {
            (
                PreviewTransport::NativeSurface,
                videorc_protocol::PreviewSurfaceBacking::CaMetalLayer,
                None,
            )
        };
        PreviewSurfacePresentParams {
            transport: Some(transport),
            backing: Some(backing),
            presented_frame_id: (self.presented_frame_id > 0).then_some(self.presented_frame_id),
            compositor_frame_lag: self.compositor_frame_lag(),
            dropped_frames: self.dropped,
            // S3.1b: source to present (the frame's age at the lease, plus
            // the lease to the commit), as main's pump reports it.
            input_to_present_latency_ms: whole(self.latencies.back().copied()),
            input_to_present_latency_p50_ms: whole(latency.p50),
            input_to_present_latency_p95_ms: whole(latency.p95),
            input_to_present_latency_p99_ms: whole(latency.p99),
            present_fps: self.own_rate(),
            interval_p95_ms: interval.p95,
            interval_p99_ms: interval.p99,
            native_preview_main_scene_mismatch_count: None,
            native_preview_main_scene_mismatch_age_ms: None,
            native_preview_main_last_skipped_scene_revision: None,
            native_preview_main_last_skipped_frame_scene_revision: None,
            native_preview_iosurface_import_live_count: self
                .import_counters
                .map(|counters| counters.live_count),
            native_preview_iosurface_import_peak_count: self
                .import_counters
                .map(|counters| counters.peak_count),
            native_preview_iosurface_import_ceiling: Some(
                self.import_counters.map_or(3, |counters| counters.ceiling),
            ),
            message,
            frame_polling_suppressed: false,
            source_pixels_present: self.source_pixels_present(),
        }
    }
}

/// The feed's handle: its orders go in, its telemetry comes out.
pub struct Feed {
    commands: mpsc::UnboundedSender<FeedCommand>,
    telemetry: Arc<Mutex<Telemetry>>,
    task: Option<JoinHandle<()>>,
}

impl Feed {
    /// Starts the feed on `handle`; it waits for the supervisor's backend.
    pub fn start(
        handle: &tokio::runtime::Handle,
        state: watch::Receiver<BackendState>,
        config: FeedConfig,
        #[cfg(target_os = "macos")] presenter: Option<PresenterClient>,
    ) -> Self {
        let (commands, inbox) = mpsc::unbounded_channel();
        #[cfg(target_os = "macos")]
        let presenter_attached = presenter.is_some();
        #[cfg(not(target_os = "macos"))]
        let presenter_attached = false;
        let telemetry = Arc::new(Mutex::new(Telemetry {
            presenter_attached,
            cpu_route: config.frame_source == FrameSource::CpuRing,
            ..Telemetry::default()
        }));
        let task = handle.spawn(run(
            state,
            config,
            inbox,
            telemetry.clone(),
            #[cfg(target_os = "macos")]
            presenter,
        ));
        Self {
            commands,
            telemetry,
            task: Some(task),
        }
    }

    pub fn send(&self, command: FeedCommand) {
        let _ = self.commands.send(command);
    }

    /// The order channel, for the watchdog.
    pub fn sender(&self) -> mpsc::UnboundedSender<FeedCommand> {
        self.commands.clone()
    }

    /// The telemetry itself, for the watchdog's ticks.
    pub fn telemetry_handle(&self) -> Arc<Mutex<Telemetry>> {
        self.telemetry.clone()
    }

    pub fn telemetry(&self) -> Telemetry {
        self.telemetry.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Asks for the report; `None` when the feed is gone.
    pub async fn report(&self) -> Option<FeedReport> {
        let (tx, rx) = oneshot::channel();
        self.send(FeedCommand::Report(tx));
        rx.await.ok()
    }

    /// Stops the feed: the lease is released, the surface destroyed, the
    /// sockets closed. Waits for it.
    pub async fn stop(mut self) {
        self.send(FeedCommand::Stop);
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(10), task).await;
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.commands.send(FeedCommand::Stop);
    }
}

#[cfg(all(test, target_os = "linux"))]
impl Feed {
    /// A feed with no task behind it: the test reads the orders it is sent.
    pub(crate) fn for_test() -> (Self, mpsc::UnboundedReceiver<FeedCommand>) {
        let (commands, inbox) = mpsc::unbounded_channel();
        let feed = Self {
            commands,
            telemetry: Arc::new(Mutex::new(Telemetry::default())),
            task: None,
        };
        (feed, inbox)
    }
}

/// The backing `preview.surface.create` names when the feed reads `orders`
/// in turn and creates the surface at the first recreate: the sinks it
/// holds by then, through the same `client_surface` the create uses.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn backing_named_at_recreate(
    orders: impl IntoIterator<Item = FeedCommand>,
) -> Option<videorc_protocol::PreviewSurfaceBacking> {
    let telemetry = Arc::new(Mutex::new(Telemetry::default()));
    let mut carried = Carried {
        bounds: None,
        suspended: false,
        parked: false,
        resting: false,
        cpu_presenter: None,
        texture: None,
        stats: Stats::new(false),
    };
    for order in orders {
        if matches!(order, FeedCommand::RecreateSurface) {
            return client_surface(FrameSource::CpuRing, &carried.cpu_sinks())
                .map(|client| client.backing);
        }
        carried.idle_command(order, &telemetry);
    }
    None
}

/// What ended a session.
enum Exit {
    Stop,
    Disconnected(String),
}

/// What carries from one session to the next (and waits for the first).
struct Carried {
    bounds: Option<PreviewSurfaceBounds>,
    /// S3.1b: the smokes' suspend outlives a reconnect.
    suspended: bool,
    /// A closed Preview's park outlives a reconnect too.
    parked: bool,
    /// So does a rest (no Preview on screen).
    resting: bool,
    #[cfg(target_os = "macos")]
    presenter: Option<PresenterClient>,
    /// S4.2c, B1: the presenter the CPU frames go to (Linux, Windows).
    cpu_presenter: Option<crate::CpuPresenterClient>,
    /// S2.3c: the texture route's sink and its per-ring-slot imports.
    texture: Option<TextureSink>,
    #[cfg(target_os = "macos")]
    imports: Vec<TextureImport>,
    stats: Stats,
}

/// One IOSurface imported on the texture sink's device.
#[cfg(target_os = "macos")]
struct TextureImport {
    iosurface_id: u32,
    width: u32,
    height: u32,
    texture: wgpu::Texture,
}

async fn run(
    mut state: watch::Receiver<BackendState>,
    config: FeedConfig,
    mut commands: mpsc::UnboundedReceiver<FeedCommand>,
    telemetry: Arc<Mutex<Telemetry>>,
    #[cfg(target_os = "macos")] presenter: Option<PresenterClient>,
) {
    let mut carried = Carried {
        bounds: None,
        suspended: false,
        parked: false,
        resting: false,
        #[cfg(target_os = "macos")]
        presenter,
        cpu_presenter: None,
        texture: None,
        #[cfg(target_os = "macos")]
        imports: Vec::new(),
        stats: Stats::new(config.record_stats),
    };
    loop {
        // Wait for a ready backend, answering the orders that need no backend.
        let bootstrap = loop {
            if let Some(bootstrap) = state.borrow_and_update().bootstrap().cloned() {
                break bootstrap;
            }
            tokio::select! {
                changed = state.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                command = commands.recv() => match command {
                    Some(FeedCommand::Stop) | None => return,
                    Some(command) => carried.idle_command(command, &telemetry),
                }
            }
        };
        let generation_state = state.clone();
        let exit = session(
            &bootstrap,
            &config,
            &mut commands,
            &telemetry,
            &mut carried,
            generation_state,
        )
        .await;
        if let Ok(mut t) = telemetry.lock() {
            t.connected = false;
            t.surface_live = false;
        }
        match exit {
            Ok(Exit::Stop) => return,
            Ok(Exit::Disconnected(reason)) => {
                config.logger.log(
                    Level::Warn,
                    &format!("[preview] feed disconnected: {reason}"),
                );
            }
            Err(error) => {
                config
                    .logger
                    .log(Level::Error, &format!("[preview] feed failed: {error:#}"));
                if let Ok(mut t) = telemetry.lock() {
                    t.last_error = Some(format!("{error:#}"));
                    t.failed_sessions += 1;
                }
            }
        }
        // Wait out the retry delay, still answering orders.
        let retry = tokio::time::sleep(RETRY_DELAY);
        tokio::pin!(retry);
        loop {
            tokio::select! {
                _ = &mut retry => break,
                changed = state.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    break;
                }
                command = commands.recv() => match command {
                    Some(FeedCommand::Stop) | None => return,
                    Some(command) => carried.idle_command(command, &telemetry),
                }
            }
        }
    }
}

impl Carried {
    #[cfg(target_os = "macos")]
    fn has_presenter(&self) -> bool {
        self.presenter.is_some()
    }

    #[cfg(target_os = "linux")]
    fn has_presenter(&self) -> bool {
        self.cpu_presenter.is_some()
    }

    /// B1: Windows' presenter is the GPUI image's mailbox.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn has_presenter(&self) -> bool {
        self.cpu_presenter.is_some()
    }

    /// S4.1d, S4.2c: the sinks the CPU ring's reader feeds.
    fn cpu_sinks(&self) -> CpuSinks {
        CpuSinks {
            texture: self.texture.clone(),
            presenter: self.cpu_presenter.clone(),
        }
    }

    fn note_sinks(&self, telemetry: &Arc<Mutex<Telemetry>>) {
        if let Ok(mut t) = telemetry.lock() {
            t.presenter_attached = self.has_presenter() || self.texture.is_some();
            t.texture_route = self.texture.is_some();
        }
    }

    /// The texture for this frame's IOSurface on the sink's device, imported
    /// when the cache has none (entries of another size are dropped, as the
    /// presenter drops its own).
    #[cfg(not(target_os = "macos"))]
    fn texture_for(
        &mut self,
        _sink: &TextureSink,
        _leased: &Leased,
    ) -> Result<wgpu::Texture, String> {
        Err(
            "IOSurface import is macOS-only; this platform's frames come from the CPU ring"
                .to_string(),
        )
    }

    #[cfg(target_os = "macos")]
    fn texture_for(
        &mut self,
        sink: &TextureSink,
        leased: &Leased,
    ) -> Result<wgpu::Texture, String> {
        if let Some(import) = self.imports.iter().find(|import| {
            import.iosurface_id == leased.iosurface_id
                && import.width == leased.width
                && import.height == leased.height
        }) {
            return Ok(import.texture.clone());
        }
        let texture = videorc_gpu_import::import_iosurface(
            &sink.device,
            leased.iosurface_id,
            leased.width,
            leased.height,
            wgpu::TextureFormat::Bgra8Unorm,
        )
        .map_err(|error| error.to_string())?;
        self.imports
            .retain(|import| import.width == leased.width && import.height == leased.height);
        if self.imports.len() >= TEXTURE_IMPORT_CACHE_SIZE {
            self.imports.remove(0);
        }
        self.imports.push(TextureImport {
            iosurface_id: leased.iosurface_id,
            width: leased.width,
            height: leased.height,
            texture: texture.clone(),
        });
        Ok(texture)
    }

    /// The surface is held down: the smokes' suspend, a closed Preview, or
    /// no Preview on screen.
    fn held(&self) -> bool {
        self.suspended || self.parked || self.resting
    }

    /// Why the surface is held down, for the log.
    fn held_why(&self) -> &'static str {
        if self.suspended {
            "suspended"
        } else if self.parked {
            "parked (the Preview is closed)"
        } else if self.resting {
            "resting (no Preview is on screen)"
        } else {
            "held"
        }
    }

    /// What brings it back, for the log.
    fn held_until(&self) -> &'static str {
        match (self.suspended, self.parked) {
            (true, true) => "the resume and the Preview opening",
            (true, false) => "the resume",
            (false, true) => "the Preview opens",
            (false, false) => "a Preview shows",
        }
    }

    fn idle_command(&mut self, command: FeedCommand, telemetry: &Arc<Mutex<Telemetry>>) {
        match command {
            FeedCommand::Bounds(bounds) => self.bounds = Some(bounds),
            #[cfg(target_os = "macos")]
            FeedCommand::Presenter(presenter) => {
                self.presenter = presenter;
                self.note_sinks(telemetry);
            }
            FeedCommand::TextureSink(sink) => {
                #[cfg(target_os = "macos")]
                if sink.is_none() {
                    // The imports keep their IOSurfaces retained: let them go.
                    self.imports.clear();
                }
                self.texture = sink;
                self.note_sinks(telemetry);
            }
            FeedCommand::CpuPresenter(presenter) => {
                self.cpu_presenter = presenter;
                self.note_sinks(telemetry);
            }
            FeedCommand::CpuFallbackReason(reason) => {
                if let Ok(mut t) = telemetry.lock() {
                    t.cpu_fallback_reason = reason;
                }
            }
            FeedCommand::Report(reply) => {
                #[cfg(target_os = "macos")]
                let presenter = self.presenter.as_ref();
                #[cfg(not(target_os = "macos"))]
                let presenter = None;
                let _ = reply.send(self.stats.report(
                    presenter,
                    &telemetry.lock().map(|t| t.clone()).unwrap_or_default(),
                ));
            }
            FeedCommand::Kick | FeedCommand::ResyncScene | FeedCommand::RecreateSurface => {}
            FeedCommand::CommitScene(reply) => {
                let _ = reply.send(Err(NOT_CONNECTED.to_string()));
            }
            FeedCommand::DrainHostCommands(reply) => {
                let _ = reply.send(Err(NOT_CONNECTED.to_string()));
            }
            FeedCommand::ReadCompositorStatus(reply) => {
                let _ = reply.send(Err(NOT_CONNECTED.to_string()));
            }
            FeedCommand::Suspend(on) => {
                self.suspended = on;
                if let Ok(mut t) = telemetry.lock() {
                    t.suspended = on;
                }
            }
            FeedCommand::Park(on) => {
                self.parked = on;
                if let Ok(mut t) = telemetry.lock() {
                    t.parked = on;
                }
            }
            FeedCommand::Rest(on) => {
                self.resting = on;
                if let Ok(mut t) = telemetry.lock() {
                    t.resting = on;
                }
            }
            FeedCommand::Stop => {}
        }
    }
}

/// What the scene and drain orders answer while no engine is connected.
const NOT_CONNECTED: &str = "The preview is not connected to Videorc's engine.";

/// One `preview.frameReady`.
#[derive(Debug, Clone)]
struct FrameReady {
    frame: CompositorFrameReady,
    received_at: Instant,
}

impl FrameReady {
    /// A kick redraws the current frame. So does a display retry, even
    /// when a texture bind or another layer already committed this ID.
    fn needs_present(
        &self,
        last_presented: Option<u64>,
        kick: bool,
        retry: Option<&DisplayRetry>,
    ) -> bool {
        kick || retry.is_some() || last_presented != Some(self.frame.frames_rendered)
    }
}

/// A skipped live draw can be the last change before a static scene goes
/// quiet. Wait alongside frame events and feed commands, without retaining
/// an IOSurface here. A callback before the wait leaves a permit.
#[derive(Clone, Debug)]
pub(crate) struct DisplayRetry {
    pub(crate) slot: Arc<tokio::sync::Notify>,
    pub(crate) deadline: Instant,
}

impl DisplayRetry {
    pub(crate) async fn wait(&self) {
        let _ = tokio::time::timeout_at(self.deadline.into(), self.slot.notified()).await;
    }
}

/// A new event supersedes a deferred draw. A display callback or its
/// timeout lets us reacquire the latest frame even on a static scene.
async fn next_frame(
    frames: &mut watch::Receiver<Option<FrameReady>>,
    retry: Option<&DisplayRetry>,
) -> Result<Option<FrameReady>, watch::error::RecvError> {
    if let Some(retry) = retry {
        tokio::select! {
            biased;
            changed = frames.changed() => changed?,
            _ = retry.wait() => {}
        }
    } else {
        frames.changed().await?;
    }
    Ok(frames.borrow_and_update().clone())
}

/// What the feed asks of a backend socket: a [`Lease`]'s calls on the lease
/// socket and the surface create on the control socket (a scripted one in
/// the tests).
trait LeaseSocket {
    fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl std::future::Future<Output = std::result::Result<Value, RpcError>> + Send;
    fn close(&self) -> impl std::future::Future<Output = ()> + Send;
    fn is_open(&self) -> bool;
}

impl LeaseSocket for BackendSocket {
    async fn request(&self, method: &str, params: Value) -> std::result::Result<Value, RpcError> {
        BackendSocket::request(self, method, params).await
    }
    async fn close(&self) {
        BackendSocket::close(self).await;
    }
    fn is_open(&self) -> bool {
        BackendSocket::is_open(self)
    }
}

/// The lease socket and its one outstanding lease.
struct Lease<S: LeaseSocket = BackendSocket> {
    socket: S,
    outstanding: Option<String>,
    /// This side closed the socket to free a lease whose outcome was lost
    /// (the socket's own state may not say so until its reader ends).
    abandoned: bool,
    /// The backend takes the presented frame's lease back inside the next
    /// acquire (`release`), so a frame costs one message pair, not two.
    /// Cleared at the first acquire that refuses it: an older backend reads
    /// `release` as an unknown field (`invalid-params`), and one out of step
    /// answers `preview-frame-busy`. From then on, this socket releases each
    /// lease separately, as before. A new socket (a new engine, an adopted
    /// one) tries again.
    fold_release: bool,
}

/// The backend refused an acquire that carried a `release`, and so did
/// nothing with it: the carried lease is still held.
fn refuses_carried_release(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<RpcError>()
        .is_some_and(|error| error.code == "invalid-params" || error.code == "preview-frame-busy")
}

impl<S: LeaseSocket> Lease<S> {
    fn new(socket: S) -> Self {
        Self {
            socket,
            outstanding: None,
            abandoned: false,
            fold_release: true,
        }
    }

    /// Retains `ready`'s frame. `Ok(None)`: the backend had no frame for that
    /// run and scene revision (it moved on). A lease the last present kept
    /// ([`Self::done_presenting`]) goes back with this acquire, or, on a
    /// backend that cannot take it there, is released first.
    async fn acquire(&mut self, ready: &CompositorFrameReady) -> Result<Option<Leased>> {
        if let Some(carried) = self.outstanding.take() {
            if self.fold_release {
                match self.acquire_once(ready, Some(carried.clone())).await {
                    Err(error) if refuses_carried_release(&error) => {
                        self.fold_release = false;
                        self.outstanding = Some(carried);
                        self.release().await?;
                    }
                    answer => return answer,
                }
            } else {
                self.outstanding = Some(carried);
                self.release().await?;
            }
        }
        self.acquire_once(ready, None).await
    }

    /// The end of a present: the frame's lease is kept for the next acquire
    /// to give back, or released now on a backend that cannot take it there.
    async fn done_presenting(&mut self) -> Result<()> {
        if self.fold_release {
            return Ok(());
        }
        self.release().await
    }

    async fn acquire_once(
        &mut self,
        ready: &CompositorFrameReady,
        release: Option<String>,
    ) -> Result<Option<Leased>> {
        if let Some(id) = &self.outstanding {
            bail!("lease {id} is still outstanding");
        }
        let lease_id = uuid::Uuid::new_v4().to_string();
        let mut params = json!({ "leaseId": lease_id });
        params["runId"] = json!(ready.run_id.clone().unwrap_or_default());
        if let Some(revision) = ready.scene_revision {
            params["sceneRevision"] = json!(revision);
        }
        if let Some(release) = &release {
            params["release"] = json!(release);
        }
        // The id is outstanding from the moment the request goes out: when
        // its answer is lost (the reply missed its deadline), the backend may
        // hold the lease on this socket, and only a release by id (or the
        // socket closing) frees it. Forgetting it would leave every later
        // acquire busy.
        self.outstanding = Some(lease_id.clone());
        let payload = match self
            .socket
            .request("preview.surface.frame.acquire", params)
            .await
        {
            Ok(payload) => payload,
            Err(error) => {
                if error.is_outcome_unknown() {
                    self.give_back_unknown().await;
                    // It may have given the carried lease back, or not:
                    // release it by id too (a backend that no longer holds it
                    // answers so).
                    if let Some(release) = release {
                        self.give_back(release).await;
                    }
                } else {
                    // The backend answered: it did nothing with this acquire,
                    // so it holds nothing new, and a carried lease is still
                    // held.
                    self.outstanding = release;
                }
                return Err(error.into());
            }
        };
        if payload.is_null() {
            self.outstanding = None;
            return Ok(None);
        }
        let frame: CompositorFrameReady = match serde_json::from_value(payload) {
            Ok(frame) => frame,
            Err(error) => {
                let _ = self.release().await;
                return Err(anyhow!("the leased frame did not parse: {error}"));
            }
        };
        let (Some(iosurface_id), Some(width), Some(height)) = (
            frame.metal_target_iosurface_id,
            frame.metal_target_width,
            frame.metal_target_height,
        ) else {
            let _ = self.release().await;
            bail!("the leased frame has no IOSurface: the Metal compositor is off or failed");
        };
        Ok(Some(Leased {
            frame_id: frame.frames_rendered,
            iosurface_id,
            width,
            height,
            acquired_at: Instant::now(),
            frame_scene_revision: frame.frame_scene_revision.or(frame.scene_revision),
            frame_age_ms: frame.frame_age_ms,
            held_total_ms: frame.held_total_ms,
        }))
    }

    /// An acquire whose outcome is unknown: release the id it named (a
    /// backend that never granted it answers so, and nothing is held). When
    /// that answer is lost too, the socket closes: the backend frees a closed
    /// socket's lease, and the closed socket ends this session, which the
    /// feed starts again after `RETRY_DELAY`.
    async fn give_back_unknown(&mut self) {
        let Some(lease_id) = self.outstanding.take() else {
            return;
        };
        self.give_back(lease_id).await;
    }

    /// Releases `lease_id` whatever the backend holds; when that answer is
    /// lost too, closes the socket (see [`Self::give_back_unknown`]).
    async fn give_back(&mut self, lease_id: String) {
        let released = self
            .socket
            .request(
                "preview.surface.frame.release",
                json!({ "leaseId": lease_id }),
            )
            .await;
        if let Err(error) = released
            && error.is_outcome_unknown()
        {
            self.abandoned = true;
            self.socket.close().await;
        }
    }

    /// The socket can still lease frames.
    fn is_live(&self) -> bool {
        !self.abandoned && self.socket.is_open()
    }

    async fn release(&mut self) -> Result<()> {
        let Some(lease_id) = self.outstanding.take() else {
            return Ok(());
        };
        let acknowledged = self
            .socket
            .request(
                "preview.surface.frame.release",
                json!({ "leaseId": lease_id }),
            )
            .await?;
        if acknowledged.as_bool() != Some(true) {
            bail!("the frame release was not acknowledged: {acknowledged}");
        }
        Ok(())
    }
}

struct Leased {
    frame_id: u64,
    iosurface_id: u32,
    width: u32,
    height: u32,
    acquired_at: Instant,
    /// S3.1b: the scene revision the frame was rendered from.
    frame_scene_revision: Option<u64>,
    /// S3.1b: how old the frame was when it was leased.
    frame_age_ms: Option<u64>,
    /// How long the compositor had held pictures on purpose.
    held_total_ms: Option<u32>,
}

/// The measurement's raw material.
struct Stats {
    on: bool,
    started_at: Instant,
    records: Vec<LayerFrameRecord>,
    lease_held_ms: Vec<f64>,
    ready_to_commit_ms: Vec<f64>,
    frame_events: u64,
    repeated: u64,
    iosurfaces: std::collections::BTreeSet<u32>,
    notes: Vec<String>,
    target_fps: u32,
}

impl Stats {
    fn new(on: bool) -> Self {
        Self {
            on,
            started_at: Instant::now(),
            records: Vec::new(),
            lease_held_ms: Vec::new(),
            ready_to_commit_ms: Vec::new(),
            frame_events: 0,
            repeated: 0,
            iosurfaces: Default::default(),
            notes: Vec::new(),
            target_fps: 60,
        }
    }

    fn report(
        &mut self,
        #[cfg(target_os = "macos")] presenter: Option<&PresenterClient>,
        #[cfg(not(target_os = "macos"))] presenter: Option<&()>,
        telemetry: &Telemetry,
    ) -> FeedReport {
        #[cfg(target_os = "macos")]
        if let Some(presenter) = presenter {
            let stamps = presenter.take_presented();
            let orphans = attach_stamps(&mut self.records, &stamps);
            if orphans > 0 {
                self.notes.push(format!(
                    "{orphans} presented-time stamps matched no recorded frame"
                ));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = presenter;
        if telemetry.cpu_route {
            self.notes.push(format!(
                "CPU route: ring generation {}, last upload to bind {:.2} ms",
                telemetry.cpu_ring_generation, telemetry.cpu_upload_to_bind_ms
            ));
        }
        FeedReport {
            seconds: self.started_at.elapsed().as_secs_f64(),
            frame_events: self.frame_events,
            summary: LayerRunSummary::of(&self.records, self.target_fps),
            lease_held_ms: Series::of(&self.lease_held_ms),
            ready_to_commit_ms: Series::of(&self.ready_to_commit_ms),
            skipped: telemetry.skipped,
            refused: telemetry.refused,
            dropped: telemetry.dropped,
            repeated: self.repeated,
            target_fps: self.target_fps,
            frame_width: telemetry.frame_width,
            frame_height: telemetry.frame_height,
            iosurfaces: self.iosurfaces.len(),
            notes: self.notes.clone(),
        }
    }
}

fn set_surface(telemetry: &Arc<Mutex<Telemetry>>, status: &PreviewSurfaceStatus) {
    if let Ok(mut t) = telemetry.lock() {
        t.backend_status = Some(status.clone());
        t.surface_live = status.state == PreviewSurfaceState::Live;
        if t.cpu_route && t.surface_live {
            // An adopted surface retains the previous feed's report ID. Seed
            // the next report without counting the previous feed's frame as ours.
            t.cpu_presentation_id_floor = t
                .cpu_presentation_id_floor
                .max(status.presented_frame_id.unwrap_or(0));
        }
        t.surface_message = status.message.clone();
        t.surface_transport = Some(status.transport);
        t.surface_backing = Some(status.backing);
        if status.width > 0 && status.height > 0 {
            t.frame_width = status.width;
            t.frame_height = status.height;
        }
    }
}

/// Commits `params` (`scene.load_from_capture_config`): its revision is the
/// app's scene from then on. Scenes the backend reports meanwhile are not
/// taken (the commit's own echo may arrive before its answer).
async fn commit_scene(
    control: &BackendSocket,
    params: &SceneConfigParams,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
    why: &str,
) -> Result<u64> {
    if let Ok(mut t) = telemetry.lock() {
        t.scene_commit_in_flight = true;
    }
    let answer = control
        .call::<SceneLoadFromCaptureConfig>(params)
        .await
        .context("scene.load_from_capture_config");
    let outcome = match answer {
        Ok(commit) if commit.applied => {
            if let Ok(mut t) = telemetry.lock() {
                t.note_scene_commit(&commit, Instant::now());
            }
            if let Some(hook) = &config.scene.on_committed {
                hook(params);
            }
            config.logger.log(
                Level::Info,
                &format!(
                    "[preview] scene committed at revision {} ({}; {why})",
                    commit.scene_revision, commit.mode
                ),
            );
            Ok(commit.scene_revision)
        }
        Ok(commit) => Err(anyhow!(
            "the scene was not applied: {}",
            commit.message.unwrap_or_else(|| commit.mode.clone())
        )),
        Err(error) => Err(error),
    };
    if let Ok(mut t) = telemetry.lock() {
        t.scene_commit_in_flight = false;
    }
    outcome
}

/// `resync-scene` while a session holds the scene: the backend's committed
/// scene becomes the app's (Electron's renderer presents committed
/// compositor truth again rather than authoring a scene).
async fn adopt_compositor_scene<S: LeaseSocket>(
    control: &S,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
) -> Result<Option<u64>> {
    let status = control
        .request(CompositorStatusGet::NAME, json!({}))
        .await
        .context("compositor.status")?;
    let status = decode_result::<CompositorStatusGet>(status).context("compositor.status")?;
    let Some(revision) = status.scene_revision else {
        return Ok(None);
    };
    if let Ok(mut t) = telemetry.lock() {
        if t.renderer_scene_revision != Some(revision) {
            t.renderer_scene_revision = Some(revision);
            t.scene_adoptions += 1;
        }
        t.scene_run_id = status.run_id.clone();
        t.compositor_scene_revision = status.scene_revision;
        t.compositor_frame_scene_revision = status.frame_scene_revision;
        t.scene = Some(SceneState::of(&status));
    }
    config.logger.log(
        Level::Info,
        &format!("[preview] resync-scene: the session's scene (revision {revision}) is the app's"),
    );
    Ok(Some(revision))
}

/// Takes the backend's queued native host commands (on the admin socket).
async fn take_host_commands(
    lease: &Lease,
    telemetry: &Arc<Mutex<Telemetry>>,
) -> Result<Vec<Value>> {
    let taken = lease
        .socket
        .request("preview.surface.take_native_host_commands", json!({}))
        .await
        .context("preview.surface.take_native_host_commands")?;
    let commands = match taken {
        Value::Array(commands) => commands,
        Value::Null => Vec::new(),
        other => bail!("the host commands were not a list: {other}"),
    };
    if let Ok(mut t) = telemetry.lock() {
        t.host_commands_taken += commands.len() as u64;
        if let Some(status) = t.backend_status.as_mut() {
            status.pending_host_command_count = 0;
        }
    }
    Ok(commands)
}

/// The surface's source as the scene shows it (Electron's main derives it
/// from the scene: a screen or window, else a camera, else synthetic).
fn surface_source(
    scene: Option<&SceneConfigParams>,
    fallback: &PreviewSurfaceSource,
) -> PreviewSurfaceSource {
    match scene {
        Some(scene) if scene.sources.window_id.is_some() => PreviewSurfaceSource::Window,
        Some(scene) if scene.sources.screen_id.is_some() => PreviewSurfaceSource::Screen,
        Some(scene) if scene.sources.camera_id.is_some() && !scene.sources.test_pattern => {
            PreviewSurfaceSource::Camera
        }
        Some(_) => PreviewSurfaceSource::Synthetic,
        None => fallback.clone(),
    }
}

/// #3114: what this app draws the Preview on, for `preview.surface.create`.
/// The CPU ring is drawn by the app itself, on the sinks the feed has
/// configured now (GPUI's image, or the Linux subsurface). It never reads
/// the reader's telemetry, which takes a new sink order only when it next
/// wakes. Without it the backend would name the Electron proof surface
/// until the first present report. The native lease (macOS) claims its
/// CAMetalLayer by presenting, so it names nothing.
fn client_surface(
    frame_source: FrameSource,
    sinks: &CpuSinks,
) -> Option<videorc_protocol::PreviewClientSurface> {
    (frame_source == FrameSource::CpuRing).then(|| videorc_protocol::PreviewClientSurface {
        transport: PreviewTransport::CpuSharedMemory,
        backing: sinks.backing(),
    })
}

/// Creates the backend's surface. Every surface the feed makes comes
/// through here: a session's first (after a connect or a reconnect) and each
/// one made again within a session.
async fn create_surface<S: LeaseSocket>(
    control: &S,
    config: &FeedConfig,
    bounds: &PreviewSurfaceBounds,
    sinks: &CpuSinks,
    telemetry: &Arc<Mutex<Telemetry>>,
) -> Result<PreviewSurfaceStatus> {
    let source = surface_source(config.scene.current().as_ref(), &config.source);
    let client_surface = client_surface(config.frame_source, sinks);
    let params = serde_json::to_value(PreviewSurfaceCreateParams {
        bounds: bounds.clone(),
        target_fps: config.target_fps,
        source,
        client_surface,
    })
    .context("preview.surface.create")?;
    let answer = control
        .request(PreviewSurfaceCreate::NAME, params)
        .await
        .context("preview.surface.create")?;
    let status = decode_result::<PreviewSurfaceCreate>(answer).context("preview.surface.create")?;
    set_surface(telemetry, &status);
    config.logger.log(
        Level::Info,
        &format!(
            "[preview] surface {:?} {}x{} @ {} fps ({:?} on {:?}){}",
            status.state,
            status.width,
            status.height,
            status.target_fps,
            status.transport,
            status.backing,
            status
                .message
                .as_deref()
                .map(|m| format!(": {m}"))
                .unwrap_or_default()
        ),
    );
    if status.state != PreviewSurfaceState::Live {
        bail!(
            "the preview surface is {:?}{}",
            status.state,
            status
                .message
                .as_deref()
                .map(|m| format!(": {m}"))
                .unwrap_or_default()
        );
    }
    // Rates count from this surface's first frame (#3113). The telemetry
    // outlives a surface and a connection, so without this a surface made
    // after a rest or a reconnect is rated over the frames and the gap
    // before it. The count of frames presented carries on.
    if let Ok(mut t) = telemetry.lock() {
        t.restart_commit_window();
    }
    Ok(status)
}

fn default_bounds() -> PreviewSurfaceBounds {
    PreviewSurfaceBounds {
        width: 1280.0,
        height: 720.0,
        scale_factor: 1.0,
        visible: Some(true),
        ..PreviewSurfaceBounds::default()
    }
}

/// One session against one backend generation.
async fn session(
    bootstrap: &BackendBootstrap,
    config: &FeedConfig,
    commands: &mut mpsc::UnboundedReceiver<FeedCommand>,
    telemetry: &Arc<Mutex<Telemetry>>,
    carried: &mut Carried,
    mut state: watch::Receiver<BackendState>,
) -> Result<Exit> {
    let control = Arc::new(
        BackendSocket::connect(
            &bootstrap.renderer(),
            Duration::from_secs(30),
            Duration::from_secs(30),
        )
        .await
        .context("the control socket")?,
    );
    let lease_socket = BackendSocket::connect(
        &bootstrap.admin(),
        Duration::from_secs(30),
        Duration::from_secs(2),
    )
    .await
    .context("the lease socket")?;
    lease_socket.set_included_events(&[]).await?;
    control
        .set_included_events(&[
            "preview.frameReady",
            "compositor.status",
            "preview.surface.status",
        ])
        .await?;
    if let Ok(mut t) = telemetry.lock() {
        t.connected = true;
        t.last_error = None;
        // A new engine: its revisions and runs are its own.
        t.renderer_scene_revision = None;
        t.scene_run_id = None;
        t.scene_commit_in_flight = false;
        t.suspended = carried.suspended;
        t.parked = carried.parked;
        t.resting = carried.resting;
    }
    let mut lease = Lease::new(lease_socket);

    // Subscribe before the surface exists so the first frame is not lost.
    let mut events = control.subscribe();
    let (frames_tx, mut frames) = watch::channel::<Option<FrameReady>>(None);
    let feeder_telemetry = telemetry.clone();
    let feeder_logger = config.logger.clone();
    let feeder = tokio::spawn(async move {
        let adopted = |t: &mut Telemetry, run: Option<&str>, revision: Option<u64>| {
            if t.note_backend_scene(run, revision) {
                feeder_logger.log(
                    Level::Info,
                    &format!(
                        "[preview] the backend's scene revision {} is the app's (committed outside the Studio's scene)",
                        revision.unwrap_or_default()
                    ),
                );
            }
        };
        loop {
            match events.recv().await {
                Ok(event) if event.event == "preview.frameReady" => {
                    if let Ok(frame) = serde_json::from_value::<CompositorFrameReady>(event.payload)
                    {
                        if let Ok(mut t) = feeder_telemetry.lock() {
                            t.note_frame_ready(&frame);
                            adopted(&mut t, frame.run_id.as_deref(), frame.scene_revision);
                        }
                        // Latest wins, like NativePreviewLatestPump.
                        let _ = frames_tx.send(Some(FrameReady {
                            frame,
                            received_at: Instant::now(),
                        }));
                    }
                }
                Ok(event) if event.event == "preview.surface.status" => {
                    if let Ok(status) =
                        serde_json::from_value::<PreviewSurfaceStatus>(event.payload)
                    {
                        set_surface(&feeder_telemetry, &status);
                    }
                }
                Ok(event) if event.event == "compositor.status" => {
                    if let Ok(status) = serde_json::from_value::<CompositorStatus>(event.payload)
                        && let Ok(mut t) = feeder_telemetry.lock()
                    {
                        t.compositor_scene_revision = status.scene_revision;
                        t.compositor_frame_scene_revision = status.frame_scene_revision;
                        if status.scene_revision.is_some() {
                            t.scene = Some(SceneState::of(&status));
                        }
                        adopted(&mut t, status.run_id.as_deref(), status.scene_revision);
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    // S4.1d: the CPU route's reader thread, for this session's ring. The
    // element's sink order may still be in the inbox (the backend was ready
    // before the first command was read): take it now, and start later when
    // it arrives during the session.
    while let Ok(command) = commands.try_recv() {
        match command {
            FeedCommand::Stop => return Ok(Exit::Stop),
            command => carried.idle_command(command, telemetry),
        }
    }
    let mut cpu = match config.frame_source {
        FrameSource::CpuRing if !carried.cpu_sinks().is_empty() => {
            start_cpu_route(carried.cpu_sinks(), config, telemetry)
        }
        FrameSource::CpuRing => {
            config.logger.log(
                Level::Info,
                "[preview] the CPU route waits for the element's sink (a presenter or the texture)",
            );
            None
        }
        FrameSource::NativeLease => None,
    };
    let outcome = session_body(
        &control,
        config,
        commands,
        telemetry,
        carried,
        &mut lease,
        &mut frames,
        &mut state,
        &mut cpu,
    )
    .await;
    if let Some(cpu) = cpu.take() {
        cpu.source.stop();
        if let Ok(mut t) = telemetry.lock() {
            t.cpu_ring_open = false;
            t.metal_target_present = false;
        }
    }
    feeder.abort();
    let _ = lease.release().await;
    if control.is_open() {
        match control.call::<PreviewSurfaceDestroy>(&()).await {
            Ok(status) => set_surface(telemetry, &status),
            Err(error) => config
                .logger
                .log(Level::Warn, &format!("[preview] surface destroy: {error}")),
        }
        let _ = take_host_commands(&lease, telemetry).await;
    }
    lease.socket.close().await;
    control.close().await;
    outcome
}

/// S3.1b: when the Studio's scene is committed. The renderer's effect runs
/// 250 ms after a change (each change restarts the wait) while nothing holds
/// the scene, and runs again once a hold ends even if nothing changed.
#[derive(Debug, Default)]
struct ScenePolicy {
    /// What this connection committed last.
    committed: Option<SceneConfigParams>,
    /// A `None` (a session, a start or a stop) was seen since then.
    held: bool,
    /// The change's 250 ms run out at.
    due: Option<tokio::time::Instant>,
    /// S3.1e: the Studio's transaction commit last held against a scene
    /// (each is adopted at most once).
    adopted: Option<u64>,
    /// #1639: the commits the engine refused in a row because a session
    /// still held its slot (`scene-reload-superseded`): each is tried again
    /// after `scene_reload_retry_delay`, as the renderer's reload effect does.
    superseded: u32,
    /// Win11 VM grind: the commits refused in a row because they named a
    /// picture the backend hasn't registered yet (see
    /// `scene_waits_for_a_background`).
    background_waits: u32,
}

impl ScenePolicy {
    /// The Studio's scene changed to `request`.
    fn changed(&mut self, request: Option<&SceneConfigParams>) {
        if request.is_none() {
            self.held = true;
        }
        self.due = Some(tokio::time::Instant::now() + SCENE_RELOAD_DELAY);
    }

    /// The wait ran out with `request` the Studio's scene: what to commit.
    /// S3.1e: a scene the Studio's own transaction committed (`adopted`) is
    /// taken as committed, never sent again. Any other scene goes out: the
    /// backend shows the transaction's now, so the scene this feed sent last
    /// is no reason to skip it (W128).
    fn due(
        &mut self,
        request: Option<SceneConfigParams>,
        adopted: Option<&(u64, SceneConfigParams)>,
    ) -> Option<SceneConfigParams> {
        self.due = None;
        let request = request?;
        if let Some((commit, params)) = adopted
            && self.adopted != Some(*commit)
        {
            self.adopted = Some(*commit);
            if *params != request {
                // What this feed sent last is off the backend, so a refused
                // try goes out again too.
                self.committed = None;
                return Some(request);
            }
            self.committed(request);
            return None;
        }
        let again = self.held || self.committed.as_ref() != Some(&request);
        again.then_some(request)
    }

    fn committed(&mut self, params: SceneConfigParams) {
        self.committed = Some(params);
        self.held = false;
        self.superseded = 0;
        self.background_waits = 0;
    }

    /// The commit named a picture still being registered: the same scene is
    /// tried again after [`BACKGROUND_WAIT`], as a change would be.
    fn background_wait(&mut self) -> Duration {
        self.background_waits = self.background_waits.saturating_add(1);
        self.due = Some(tokio::time::Instant::now() + BACKGROUND_WAIT);
        BACKGROUND_WAIT
    }

    /// #1639: the engine refused the commit because a session still held its
    /// slot (a stop still finalizing, a Clips ring, a performance check's
    /// hidden session). Nothing failed: the same scene is tried again after
    /// the backoff (1 s, doubling, at most 15 s), and a change in between
    /// takes over as any change does. Returns the wait.
    fn superseded(&mut self) -> Duration {
        let wait = scene_reload_retry_delay(self.superseded);
        self.superseded = self.superseded.saturating_add(1);
        self.due = Some(tokio::time::Instant::now() + wait);
        wait
    }
}

/// #1639: whether a failed commit is the engine's "a session took the slot
/// first" refusal, which the policy retries instead of dropping.
fn scene_reload_was_superseded(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<RpcError>()
            .is_some_and(is_scene_reload_superseded)
    })
}

/// The commit was refused because a session still held the engine's slot:
/// schedule the retry, and say so once per streak (an Info, not a warning:
/// nothing failed; a Clips ring can hold the slot for long, and its retries
/// stay quiet; the commit's own line says when it lands).
fn retry_superseded_commit(policy: &mut ScenePolicy, config: &FeedConfig) {
    let wait = policy.superseded();
    if policy.superseded > 1 {
        return;
    }
    config.logger.log(
        Level::Info,
        &format!(
            "[preview] the Studio's scene waits: a session still holds the engine (scene-reload-superseded); trying again in {} ms",
            wait.as_millis()
        ),
    );
}

/// #3622: the engine refused the Studio's scene because a session holds its
/// slot. The session draws a scene of its own, so while the app knows no scene
/// revision that one is the app's: a Clips buffer keeps the slot for as long as
/// it runs, and without a revision the Preview's first-frame contract could not
/// be met until it let go. The status event that named it may have gone out
/// before this connection listened.
async fn adopt_session_scene_if_unknown<S: LeaseSocket>(
    control: &S,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
) {
    let known = telemetry
        .lock()
        .is_ok_and(|t| t.renderer_scene_revision.is_some());
    if known {
        return;
    }
    if let Err(error) = adopt_compositor_scene(control, config, telemetry).await {
        config.logger.log(
            Level::Warn,
            &format!("[preview] the session's scene could not be read: {error:#}"),
        );
    }
}

/// How soon a commit naming a picture the backend doesn't know yet is tried
/// again, and how many times (10 s in all) before it is the warning it was.
/// Registering every bundled picture took about 4.6 s on the Win11 VM, so the
/// retry is short and steady, not the superseded backoff (1, 3, 7 s).
const BACKGROUND_WAIT: Duration = Duration::from_millis(250);
const BACKGROUND_WAITS: u32 = 40;

/// Win11 VM grind (2026-12-17): at each READY the app registers its pictures
/// one by one (`bundled_backgrounds`), and the first commit can name one (a
/// live background's still) before it is registered. The backend refuses it
/// (`managed-background-rejected`, "... is not registered.") and the Preview
/// waited about 5 s for the watchdog's resync on every launch with a live
/// background. Such a commit is tried again every [`BACKGROUND_WAIT`]; a
/// picture that never registers is a warning after [`BACKGROUND_WAITS`].
fn scene_waits_for_a_background(error: &anyhow::Error, policy: &ScenePolicy) -> bool {
    policy.background_waits < BACKGROUND_WAITS
        && error.chain().any(|cause| {
            cause.downcast_ref::<RpcError>().is_some_and(|error| {
                error.code == "managed-background-rejected"
                    && error.message.contains("is not registered")
            })
        })
}

/// The commit named a picture still being registered: try again soon, and
/// say so once per streak.
fn retry_background_commit(policy: &mut ScenePolicy, config: &FeedConfig) {
    let wait = policy.background_wait();
    if policy.background_waits > 1 {
        return;
    }
    config.logger.log(
        Level::Info,
        &format!(
            "[preview] the Studio's scene waits: its background picture is still being registered; trying again in {} ms",
            wait.as_millis()
        ),
    );
}

/// S4.1d: the CPU route's reader and its requests to the session.
struct CpuRoute {
    source: CpuFrameSource,
    inbox: mpsc::UnboundedReceiver<CpuRequest>,
}

/// S4.1d, S4.2c: the sinks changed (a route switch, a presenter attached
/// or detached): the reader takes them, or starts now that there is one.
fn sync_cpu_sinks(
    cpu: &mut Option<CpuRoute>,
    carried: &Carried,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
) -> bool {
    if config.frame_source != FrameSource::CpuRing {
        return false;
    }
    let sinks = carried.cpu_sinks();
    match cpu.as_ref() {
        Some(route) => route.source.set_sinks(sinks),
        None if !sinks.is_empty() => {
            *cpu = start_cpu_route(sinks, config, telemetry);
            return cpu.is_some();
        }
        None => {}
    }
    false
}

/// S4.1d: starts the CPU frame reader for `sinks`; a failure is logged and
/// leaves the route without frames (the contract declares it).
fn start_cpu_route(
    sinks: CpuSinks,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
) -> Option<CpuRoute> {
    let (requests, inbox) = mpsc::unbounded_channel();
    match CpuFrameSource::start(
        sinks,
        telemetry.clone(),
        config.logger.clone(),
        requests,
        tokio::runtime::Handle::current(),
    ) {
        Ok(source) => Some(CpuRoute { source, inbox }),
        Err(error) => {
            config.logger.log(
                Level::Error,
                &format!("[preview] the CPU frame reader did not start: {error}"),
            );
            if let Ok(mut t) = telemetry.lock() {
                t.last_error = Some(format!("the CPU frame reader did not start: {error}"));
            }
            None
        }
    }
}

/// S4.1d: `preview.cpu.open` on the lease socket (the ring closes with it);
/// the ring, when the backend has one, goes to the reader thread.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RingOpen {
    Ready,
    Waiting,
    Failed,
    Disconnected(String),
}

#[derive(Debug, Clone, Copy)]
enum RingRequest {
    Open,
    Status,
}

impl RingRequest {
    fn method(self) -> &'static str {
        match self {
            Self::Open => "preview.cpu.open",
            Self::Status => "preview.cpu.status",
        }
    }
}

/// Work still owed to a created surface. Scene commit and ring acquisition
/// are retried independently of frame arrival.
#[derive(Default)]
struct SurfaceStartup {
    scene_due: Option<tokio::time::Instant>,
    session_owns_scene: bool,
    ring: Option<(RingRequest, tokio::time::Instant)>,
    /// When the scene's hold on presentation ends even without a commit
    /// ([`STARTUP_SCENE_HOLD_LIMIT`] after the surface was created).
    hold_until: Option<tokio::time::Instant>,
    /// The hold ran out: frames present while the scene keeps retrying.
    hold_lapsed: bool,
}

enum StartupScene {
    Ready,
    SessionOwned,
    Failed,
}

impl SurfaceStartup {
    fn start(scene_pending: bool, has_cpu: bool) -> Self {
        let now = tokio::time::Instant::now();
        Self {
            scene_due: scene_pending.then_some(now),
            ring: has_cpu.then_some((RingRequest::Open, now)),
            hold_until: scene_pending.then_some(now + STARTUP_SCENE_HOLD_LIMIT),
            ..Self::default()
        }
    }

    /// The hold's deadline while it still keeps frames back.
    fn hold_deadline(&self) -> Option<tokio::time::Instant> {
        if self.can_present() {
            None
        } else {
            self.hold_until
        }
    }

    /// Ends the hold once its deadline has passed at `now`. True the one time
    /// it ends, so the caller logs it once.
    fn lapse_hold(&mut self, now: tokio::time::Instant) -> bool {
        let due = self.hold_deadline().is_some_and(|deadline| now >= deadline);
        if due {
            self.hold_lapsed = true;
        }
        due
    }

    fn scene_result(&mut self, result: StartupScene, retry_delay: Duration) {
        self.session_owns_scene = matches!(result, StartupScene::SessionOwned);
        self.scene_due = (!matches!(result, StartupScene::Ready))
            .then(|| tokio::time::Instant::now() + retry_delay);
    }

    fn complete_scene_if_current(
        &mut self,
        committed: &SceneConfigParams,
        current: Option<&SceneConfigParams>,
    ) -> bool {
        if self.scene_due.is_some() && current == Some(committed) {
            self.scene_result(StartupScene::Ready, Duration::ZERO);
            true
        } else {
            false
        }
    }

    fn can_present(&self) -> bool {
        // A session holding the scene can supply its live program while
        // the Studio's scene waits to be committed. A hold that ran out
        // presents the backend's frames while the commit retries.
        self.scene_due.is_none() || self.session_owns_scene || self.hold_lapsed
    }

    fn ring_request(&self) -> Option<(RingRequest, tokio::time::Instant)> {
        self.can_present().then_some(self.ring).flatten()
    }

    fn request_ring(&mut self, request: RingRequest) {
        self.ring = Some((request, tokio::time::Instant::now()));
    }

    fn ring_result(&mut self, result: RingOpen) {
        let now = tokio::time::Instant::now();
        self.ring = match result {
            RingOpen::Ready | RingOpen::Disconnected(_) => None,
            RingOpen::Waiting => Some((RingRequest::Status, now + FIRST_CPU_RING_POLL)),
            RingOpen::Failed => self
                .ring
                .map(|(request, _)| (request, now + SURFACE_RETRY_DELAY)),
        };
    }
}

fn classify_ring_rpc_failure(error: &RpcError, closed_reason: Option<String>) -> Option<String> {
    closed_reason.or_else(|| (error.code == codes::NOT_CONNECTED).then(|| error.to_string()))
}

async fn open_cpu_ring(
    lease: &Lease,
    cpu: &CpuRoute,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
    method: &str,
) -> RingOpen {
    let error = match lease.socket.request(method, json!({})).await {
        Ok(payload) => match serde_json::from_value::<PreviewCpuRingStatus>(payload) {
            Ok(status) => {
                let Some(ring) = status.ring else {
                    return RingOpen::Waiting;
                };
                config.logger.log(
                    Level::Info,
                    &format!(
                        "[preview] CPU preview ring generation {}: {}x{}, {} frames written so far",
                        ring.generation, ring.width, ring.height, status.frames_written
                    ),
                );
                cpu.source.set_ring(Some(ring));
                return RingOpen::Ready;
            }
            Err(error) => format!("unreadable ring status: {error}"),
        },
        Err(error) => {
            if let Some(reason) = classify_ring_rpc_failure(&error, lease.socket.closed_reason()) {
                config.logger.log(
                    Level::Warn,
                    &format!("[preview] {method}: lease socket closed ({reason}); reconnecting"),
                );
                if let Ok(mut t) = telemetry.lock() {
                    t.last_error = Some(format!("{method}: {reason}"));
                }
                return RingOpen::Disconnected(reason);
            }
            error.to_string()
        }
    };
    config.logger.log(
        Level::Warn,
        &format!("[preview] {method}: {error}; retrying"),
    );
    if let Ok(mut t) = telemetry.lock() {
        t.last_error = Some(format!("{method}: {error}"));
    }
    RingOpen::Failed
}

#[allow(clippy::too_many_arguments)]
async fn session_body(
    control: &Arc<BackendSocket>,
    config: &FeedConfig,
    commands: &mut mpsc::UnboundedReceiver<FeedCommand>,
    telemetry: &Arc<Mutex<Telemetry>>,
    carried: &mut Carried,
    lease: &mut Lease,
    frames: &mut watch::Receiver<Option<FrameReady>>,
    state: &mut watch::Receiver<BackendState>,
    cpu: &mut Option<CpuRoute>,
) -> Result<Exit> {
    carried.stats.target_fps = config.target_fps;
    let mut scene_rx = config.scene.rx.clone();
    let mut scene_open = true;
    // A commit from before this connection says nothing about its scene.
    let mut policy = ScenePolicy {
        adopted: config.scene.adopted_now().map(|(commit, _)| commit),
        ..ScenePolicy::default()
    };

    // S3.1b: the Studio's scene first (its settings load on this same
    // engine connection, so it may take a moment to be there); the surface
    // is created on the backend's own scene if it never comes.
    if scene_rx.borrow().is_none() {
        let deadline = tokio::time::sleep(FIRST_SCENE_WAIT);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                changed = scene_rx.changed() => {
                    if changed.is_err() {
                        scene_open = false;
                        break;
                    }
                    if scene_rx.borrow().is_some() {
                        break;
                    }
                }
                command = commands.recv() => match command {
                    Some(FeedCommand::Stop) | None => return Ok(Exit::Stop),
                    Some(command) => carried.idle_command(command, telemetry),
                }
            }
        }
    }
    let first = scene_rx.borrow_and_update().clone();
    match first {
        Some(params) => match commit_scene(control, &params, config, telemetry, "connected").await {
            Ok(_) => policy.committed(params),
            Err(error) if scene_reload_was_superseded(&error) => {
                retry_superseded_commit(&mut policy, config);
                adopt_session_scene_if_unknown(control.as_ref(), config, telemetry).await;
            }
            Err(error) if scene_waits_for_a_background(&error, &policy) => retry_background_commit(&mut policy, config),
            Err(error) => config.logger.log(
                Level::Warn,
                &format!("[preview] the Studio's scene was not committed: {error:#}"),
            ),
        },
        None => config.logger.log(
            Level::Info,
            "[preview] no Studio scene to commit yet (a session or the settings hold it): the backend's scene is shown",
        ),
    }

    // The UI places the layer a few event-loop turns after show(); the
    // surface is created on those bounds, or on a default and resized.
    if carried.bounds.is_none() {
        let deadline = tokio::time::sleep(FIRST_BOUNDS_WAIT);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                command = commands.recv() => match command {
                    Some(FeedCommand::Stop) | None => return Ok(Exit::Stop),
                    Some(command) => carried.idle_command(command, telemetry),
                }
            }
            if carried.bounds.is_some() {
                break;
            }
        }
    }
    let mut sent_bounds = carried.bounds.clone().unwrap_or_else(default_bounds);
    let mut surface_up = !carried.held();
    let mut startup = SurfaceStartup::default();
    if surface_up {
        create_surface(
            control.as_ref(),
            config,
            &sent_bounds,
            &carried.cpu_sinks(),
            telemetry,
        )
        .await?;
        drain_if_pending(lease, config, telemetry).await;
        startup = SurfaceStartup::start(false, cpu.is_some());
    } else {
        config.logger.log(
            Level::Info,
            &format!(
                "[preview] {}: no surface until {}",
                carried.held_why(),
                carried.held_until()
            ),
        );
    }

    let mut bounds_in_flight: Option<JoinHandle<Result<PreviewSurfaceStatus, RpcError>>> = None;
    let mut bounds_sent_at = Instant::now();
    let mut last_presented: Option<u64> = None;
    let mut awaiting_resume_frame = None;
    let mut report_tick = tokio::time::interval(PRESENT_REPORT_INTERVAL);
    report_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut log_tick = tokio::time::interval(Duration::from_secs(10));
    log_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut presented_at_last_log = 0u64;
    let mut kick = false;
    // S2.3c: the frame the ring wait saw while a lease was held; presented
    // next (through the select, so orders still get their turn).
    let mut pending: Option<FrameReady> = None;
    let mut display_retry: Option<DisplayRetry> = None;

    loop {
        if !surface_up && !carried.held() {
            sent_bounds = carried.bounds.clone().unwrap_or_else(default_bounds);
            create_surface(
                control.as_ref(),
                config,
                &sent_bounds,
                &carried.cpu_sinks(),
                telemetry,
            )
            .await?;
            surface_up = true;
            bounds_sent_at = Instant::now();
            last_presented = None;
            awaiting_resume_frame = telemetry.lock().ok().map(|t| t.presented);
            // The recreated surface needs the Studio's current scene even
            // when its parameters match the previous surface's commit.
            startup = SurfaceStartup::start(true, cpu.is_some());
            drain_if_pending(lease, config, telemetry).await;
            config.logger.log(
                Level::Info,
                "[preview] surface created; waiting for the first frame to commit",
            );
        }

        // The latest bounds go out once the previous update answered.
        if surface_up
            && bounds_in_flight.is_none()
            && let Some(bounds) = carried.bounds.as_ref()
            && *bounds != sent_bounds
            && bounds_sent_at.elapsed() >= BOUNDS_UPDATE_SPACING
        {
            sent_bounds = bounds.clone();
            bounds_sent_at = Instant::now();
            let control = control.clone();
            let params = PreviewSurfaceBoundsParams {
                bounds: sent_bounds.clone(),
            };
            bounds_in_flight = Some(tokio::spawn(async move {
                control.call::<PreviewSurfaceUpdateBounds>(&params).await
            }));
        }
        let scene_due = policy.due;
        let scene_startup_due = startup.scene_due;
        let hold_deadline = startup.hold_deadline();
        let ring_startup = startup.ring_request();
        let can_present = surface_up && startup.can_present();
        let bounds_due = surface_up
            && bounds_in_flight.is_none()
            && carried
                .bounds
                .as_ref()
                .is_some_and(|bounds| *bounds != sent_bounds);
        tokio::select! {
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(bounds_sent_at + BOUNDS_UPDATE_SPACING)), if bounds_due => {}
            _ = tokio::time::sleep_until(scene_startup_due.unwrap_or_else(tokio::time::Instant::now)), if surface_up && scene_startup_due.is_some() => {
                let request = scene_rx.borrow().clone();
                let mut retry_delay = SURFACE_RETRY_DELAY;
                let outcome = match request {
                    Some(params) => match commit_scene(control, &params, config, telemetry, "the surface was created again").await {
                        Ok(_) => {
                            policy.committed(params);
                            policy.due = None;
                            StartupScene::Ready
                        }
                        Err(error) if scene_reload_was_superseded(&error) => {
                            retry_superseded_commit(&mut policy, config);
                            if let Some(due) = policy.due.take() {
                                retry_delay = due.saturating_duration_since(tokio::time::Instant::now());
                            }
                            adopt_session_scene_if_unknown(control.as_ref(), config, telemetry).await;
                            StartupScene::SessionOwned
                        }
                        Err(error) => {
                            config.logger.log(Level::Warn, &format!("[preview] the scene was not committed to the new surface: {error:#}; retrying"));
                            StartupScene::Failed
                        }
                    },
                    None => StartupScene::Ready,
                };
                if matches!(outcome, StartupScene::Ready | StartupScene::SessionOwned)
                    && config.frame_source == FrameSource::NativeLease
                {
                    pending = frames.borrow().clone();
                }
                startup.scene_result(outcome, retry_delay);
            }
            _ = tokio::time::sleep_until(hold_deadline.unwrap_or_else(tokio::time::Instant::now)), if surface_up && hold_deadline.is_some() => {
                if startup.lapse_hold(tokio::time::Instant::now()) {
                    config.logger.log(Level::Warn, &format!(
                        "[preview] the scene has not committed to the new surface after {} ms; presenting the backend's frames while the commit keeps retrying",
                        STARTUP_SCENE_HOLD_LIMIT.as_millis()
                    ));
                    if config.frame_source == FrameSource::NativeLease {
                        pending = frames.borrow().clone();
                    }
                }
            }
            _ = tokio::time::sleep_until(ring_startup.map(|(_, due)| due).unwrap_or_else(tokio::time::Instant::now)), if surface_up && ring_startup.is_some() && cpu.is_some() => {
                let (request, _) = ring_startup.expect("checked");
                let cpu = cpu.as_ref().expect("checked");
                match open_cpu_ring(lease, cpu, config, telemetry, request.method()).await {
                    RingOpen::Disconnected(reason) => return Ok(Exit::Disconnected(reason)),
                    result => startup.ring_result(result),
                }
            }
            _ = std::future::ready(()), if pending.is_some() && can_present => {
                let ready = pending.take().expect("checked");
                (pending, display_retry) = present_one(&ready, config, telemetry, carried, lease, frames, &mut last_presented, kick, display_retry.as_ref()).await?;
                kick = false;
            }
            frame = next_frame(frames, display_retry.as_ref()), if pending.is_none() => {
                let ready = match frame {
                    Ok(Some(ready)) => ready,
                    Ok(None) => continue,
                    Err(_) => return Ok(Exit::Disconnected("the frame feeder ended".to_string())),
                };
                if can_present {
                    (pending, display_retry) = present_one(&ready, config, telemetry, carried, lease, frames, &mut last_presented, kick, display_retry.as_ref()).await?;
                    kick = false;
                } else {
                    display_retry = None;
                }
            }
            changed = scene_rx.changed(), if scene_open => {
                if changed.is_err() {
                    scene_open = false;
                } else {
                    let request = scene_rx.borrow_and_update().clone();
                    policy.changed(request.as_ref());
                    if startup.scene_due.is_some() {
                        startup.scene_due = policy.due;
                    }
                }
            }
            _ = tokio::time::sleep_until(scene_due.unwrap_or_else(tokio::time::Instant::now)), if scene_due.is_some() && scene_startup_due.is_none() => {
                let request = scene_rx.borrow().clone();
                let adopted = config.scene.adopted_now();
                let adopting = adopted.as_ref().is_some_and(|(commit, params)| {
                    policy.adopted != Some(*commit) && Some(params) == request.as_ref()
                });
                if adopting {
                    config.logger.log(Level::Info, "[preview] the Studio's scene was committed by its own layout transaction: adopted, not committed again");
                }
                if let Some(params) = policy.due(request, adopted.as_ref()) {
                    match commit_scene(control, &params, config, telemetry, "the Studio's scene changed").await {
                        Ok(_) => policy.committed(params),
                        Err(error) if scene_reload_was_superseded(&error) => {
                            retry_superseded_commit(&mut policy, config);
                            adopt_session_scene_if_unknown(control.as_ref(), config, telemetry).await;
                        }
                        Err(error) if scene_waits_for_a_background(&error, &policy) => retry_background_commit(&mut policy, config),
                        Err(error) => config.logger.log(Level::Warn, &format!("[preview] the Studio's scene was not committed: {error:#}")),
                    }
                }
            }
            request = async { cpu.as_mut().expect("checked").inbox.recv().await }, if cpu.is_some() => {
                match request {
                    Some(CpuRequest::Reopen) => {
                        if surface_up && startup.ring.is_none() {
                            startup.request_ring(RingRequest::Status);
                        }
                    }
                    None => {
                        // The reader thread ended (a panic is the only way):
                        // the route is down, by name, and this arm is off.
                        config.logger.log(Level::Error, "[preview] the CPU frame reader ended; no frames can show until the surface is recreated");
                        if let Ok(mut t) = telemetry.lock() {
                            t.last_error = Some("the CPU frame reader ended".to_string());
                            t.cpu_ring_open = false;
                            t.metal_target_present = false;
                        }
                        *cpu = None;
                        startup.ring = None;
                    }
                }
            }
            command = commands.recv() => match command {
                Some(FeedCommand::Stop) | None => return Ok(Exit::Stop),
                Some(FeedCommand::Kick) => {
                    if let Some(cpu) = cpu.as_ref() {
                        cpu.source.kick();
                    }
                    kick = true;
                    let ready = frames.borrow().clone();
                    if let Some(ready) = ready && can_present {
                        (pending, display_retry) = present_one(&ready, config, telemetry, carried, lease, frames, &mut last_presented, kick, display_retry.as_ref()).await?;
                        kick = false;
                    }
                }
                Some(FeedCommand::TextureSink(sink)) => {
                    carried.idle_command(FeedCommand::TextureSink(sink), telemetry);
                    if sync_cpu_sinks(cpu, carried, config, telemetry) && surface_up {
                        startup.request_ring(RingRequest::Open);
                    }
                }
                Some(FeedCommand::CpuPresenter(presenter)) => {
                    carried.idle_command(FeedCommand::CpuPresenter(presenter), telemetry);
                    if sync_cpu_sinks(cpu, carried, config, telemetry) && surface_up {
                        startup.request_ring(RingRequest::Open);
                    }
                }
                Some(FeedCommand::ResyncScene) => {
                    let request = scene_rx.borrow().clone();
                    let outcome = match request {
                        Some(params) => match commit_scene(control, &params, config, telemetry, "resync-scene").await {
                            Ok(_) => {
                                let current = scene_rx.borrow().clone();
                                let startup_resolved = startup.complete_scene_if_current(&params, current.as_ref());
                                policy.committed(params);
                                if startup_resolved {
                                    policy.due = None;
                                    if config.frame_source == FrameSource::NativeLease {
                                        pending = frames.borrow().clone();
                                    }
                                }
                                Ok(())
                            }
                            // A session holds the slot (a Clips buffer does so for
                            // as long as it runs): its scene is what shows, and the
                            // policy still owes the Studio's (#3622).
                            Err(error) if scene_reload_was_superseded(&error) => {
                                adopt_compositor_scene(control.as_ref(), config, telemetry).await.map(|_| ())
                            }
                            Err(error) => Err(error),
                        },
                        None => adopt_compositor_scene(control.as_ref(), config, telemetry).await.map(|_| ()),
                    };
                    if let Err(error) = outcome {
                        config.logger.log(Level::Warn, &format!("[preview] resync-scene: {error:#}"));
                    }
                }
                Some(FeedCommand::CommitScene(reply)) => {
                    let request = scene_rx.borrow().clone();
                    let answer = match request {
                        Some(params) => match commit_scene(control, &params, config, telemetry, "asked to commit again").await {
                            Ok(revision) => {
                                let current = scene_rx.borrow().clone();
                                let startup_resolved = startup.complete_scene_if_current(&params, current.as_ref());
                                policy.committed(params);
                                if startup_resolved {
                                    policy.due = None;
                                    if config.frame_source == FrameSource::NativeLease {
                                        pending = frames.borrow().clone();
                                    }
                                }
                                Ok(revision)
                            }
                            Err(error) => Err(format!("{error:#}")),
                        },
                        None => Err(SCENE_HELD.to_string()),
                    };
                    let _ = reply.send(answer);
                }
                Some(command @ (FeedCommand::RecreateSurface | FeedCommand::Suspend(_) | FeedCommand::Park(_) | FeedCommand::Rest(_))) => {
                    let reset = matches!(&command, FeedCommand::RecreateSurface);
                    if let Some(cpu) = cpu.as_ref() {
                        match &command {
                            FeedCommand::RecreateSurface | FeedCommand::Suspend(true) | FeedCommand::Park(true) => cpu.source.set_ring(None),
                            FeedCommand::Rest(true) if surface_up => cpu.source.rest_ring(),
                            _ => {}
                        }
                    }
                    if !reset {
                        carried.idle_command(command, telemetry);
                    }
                    if surface_up && (reset || carried.held()) {
                        pending = None;
                        display_retry = None;
                        startup = SurfaceStartup::default();
                        awaiting_resume_frame = None;
                        if let Some(bounds) = bounds_in_flight.take() {
                            bounds.abort();
                        }
                        let _ = lease.release().await;
                        match control.call::<PreviewSurfaceDestroy>(&()).await {
                            Ok(status) => set_surface(telemetry, &status),
                            Err(error) => config.logger.log(Level::Warn, &format!("[preview] destroy: {error}")),
                        }
                        surface_up = false;
                        if carried.held() {
                            config.logger.log(Level::Info, &format!("[preview] {}: the surface is down until {}", carried.held_why(), carried.held_until()));
                        }
                    }
                }
                Some(FeedCommand::ReadCompositorStatus(reply)) => {
                    let answer = control.call::<CompositorStatusGet>(&()).await.map_err(|error| error.to_string());
                    if let Ok(status) = &answer
                        && let Ok(mut t) = telemetry.lock()
                    {
                        t.compositor_scene_revision = status.scene_revision;
                        t.compositor_frame_scene_revision = status.frame_scene_revision;
                        t.scene = Some(SceneState::of(status));
                    }
                    let _ = reply.send(answer);
                }
                Some(FeedCommand::DrainHostCommands(reply)) => {
                    let answer = take_host_commands(lease, telemetry).await.map_err(|error| format!("{error:#}"));
                    if let Ok(commands) = &answer && !commands.is_empty() {
                        config.logger.log(Level::Info, &format!("[preview] took {} native host command(s); the element places its own layer", commands.len()));
                    }
                    let _ = reply.send(answer);
                }
                Some(command) => carried.idle_command(command, telemetry),
            },
            result = async { bounds_in_flight.as_mut().expect("checked").await }, if bounds_in_flight.is_some() => {
                bounds_in_flight = None;
                match result {
                    Ok(Ok(status)) => {
                        set_surface(telemetry, &status);
                        if status.pending_host_command_count > 0 {
                            drain_if_pending(lease, config, telemetry).await;
                        }
                    }
                    Ok(Err(error)) => config.logger.log(Level::Warn, &format!("[preview] update_bounds: {error}")),
                    Err(error) => config.logger.log(Level::Warn, &format!("[preview] update_bounds task: {error}")),
                }
            }
            _ = report_tick.tick(), if surface_up => {
                let (params, presented) = telemetry.lock()
                    .map(|t| (t.present_params(), t.presented))
                    .unwrap_or_else(|_| (Telemetry::default().present_params(), 0));
                if startup.can_present()
                    && startup.ring.is_none()
                    && awaiting_resume_frame.is_some_and(|before| presented > before)
                {
                    awaiting_resume_frame = None;
                    config.logger.log(Level::Info, "[preview] first frame committed after surface recreation");
                }
                let control = control.clone();
                let telemetry = telemetry.clone();
                tokio::spawn(async move {
                    // S4.2c: the answer is the surface's status with the
                    // backing the report named (a route switch shows there
                    // within a report), so the telemetry's surface follows it.
                    if let Ok(answer) = control.request("preview.surface.present", serde_json::to_value(params).unwrap_or(Value::Null)).await
                        && let Ok(status) = serde_json::from_value::<PreviewSurfaceStatus>(answer)
                    {
                        set_surface(&telemetry, &status);
                    }
                });
            }
            _ = log_tick.tick() => {
                let t = telemetry.lock().map(|t| t.clone()).unwrap_or_default();
                let interval = t.commit_interval();
                // #3113: "presented" is a frame copied to GPUI's image. The
                // presenter counts what the UI took out of its mailbox, which
                // is before the image is built and painted: the two counts
                // show the mailbox keeping up, not how often GPUI painted.
                let painted = carried.cpu_sinks().image_stats().map(|image| format!(
                    "; GPUI image: {} copied, {} taken by the UI, {} replaced before the UI took them",
                    image.copied, image.taken, image.replaced
                )).unwrap_or_default();
                config.logger.log(Level::Info, &format!(
                    "[preview] {} frames presented (+{} in 10 s, {:.2}/s), commit interval p95 {:.2} ms, skipped {}, dropped {}, {}x{}; layer {}, texture {}{}; scene revision {} (shown {}); the backend's status says {:?} on {:?}{painted}",
                    t.presented,
                    t.presented - presented_at_last_log,
                    t.present_fps().unwrap_or(0.0),
                    interval.p95.unwrap_or(0.0),
                    t.skipped,
                    t.dropped,
                    t.frame_width,
                    t.frame_height,
                    t.layer_presented,
                    t.texture_frames,
                    if t.texture_route { " (texture route on)" } else { "" },
                    t.renderer_scene_revision.map(|revision| revision.to_string()).unwrap_or_else(|| "none".to_string()),
                    t.presented_scene_revision.map(|revision| revision.to_string()).unwrap_or_else(|| "none".to_string()),
                    t.surface_transport,
                    t.surface_backing
                ));
                presented_at_last_log = t.presented;
            }
            changed = state.changed() => {
                // The supervisor moved on (a restart): this generation's
                // sockets are dead or about to be.
                if changed.is_err() || !state.borrow().is_ready() {
                    return Ok(Exit::Disconnected("the engine generation ended".to_string()));
                }
            }
            reason = control.wait_closed() => {
                return Ok(Exit::Disconnected(reason));
            }
            reason = lease.socket.wait_closed() => {
                return Ok(Exit::Disconnected(reason));
            }
        }
    }
}

/// What `CommitScene` answers while a session holds the scene.
pub const SCENE_HELD: &str =
    "A recording or livestream holds the scene; the preview shows the session's scene.";

/// S3.1b: the backend queues native host commands for Electron main's
/// helper; the element places its own layer, so a queue left behind is
/// taken and logged (the readiness gates want it empty).
async fn drain_if_pending(lease: &Lease, config: &FeedConfig, telemetry: &Arc<Mutex<Telemetry>>) {
    let pending = telemetry
        .lock()
        .ok()
        .and_then(|t| {
            t.backend_status
                .as_ref()
                .map(|status| status.pending_host_command_count)
        })
        .unwrap_or(0);
    if pending == 0 {
        return;
    }
    if let Err(error) = take_host_commands(lease, telemetry).await {
        config
            .logger
            .log(Level::Warn, &format!("[preview] host commands: {error:#}"));
    }
}

/// Leases `ready`'s frame, hands it to the sinks (the layer's presenter, the
/// texture route, or both), waits until each is done with it and releases
/// it. Returns any frame event observed during the texture ring wait and
/// any wakeup for a draw deferred by the display.
#[allow(clippy::too_many_arguments)]
async fn present_one(
    ready: &FrameReady,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
    carried: &mut Carried,
    lease: &mut Lease,
    frames: &mut watch::Receiver<Option<FrameReady>>,
    last_presented: &mut Option<u64>,
    kick: bool,
    retry: Option<&DisplayRetry>,
) -> Result<(Option<FrameReady>, Option<DisplayRetry>)> {
    carried.stats.frame_events += 1;
    if config.frame_source == FrameSource::CpuRing {
        // S4.1d: the ring's reader presents on its own thread; the event
        // only keeps the telemetry's `framesRendered` moving.
        return Ok((None, None));
    }
    if ready.frame.metal_target_iosurface_id.is_none() {
        return Ok((None, None));
    }
    if !ready.needs_present(*last_presented, kick, retry) {
        return Ok((None, None));
    }
    let leased = match lease.acquire(&ready.frame).await {
        Ok(Some(leased)) => leased,
        Ok(None) => {
            if let Ok(mut t) = telemetry.lock() {
                t.refused += 1;
            }
            return Ok((None, None));
        }
        Err(error) => {
            if let Ok(mut t) = telemetry.lock() {
                t.dropped += 1;
                t.last_error = Some(format!("{error:#}"));
            }
            // A dead lease socket ends the session; a refused frame does not.
            if !lease.is_live() {
                return Err(error);
            }
            config
                .logger
                .log(Level::Warn, &format!("[preview] lease: {error:#}"));
            return Ok((None, None));
        }
    };
    if carried.stats.on {
        carried.stats.iosurfaces.insert(leased.iosurface_id);
        if *last_presented == Some(leased.frame_id) {
            carried.stats.repeated += 1;
        }
    }

    // The texture route's half: import (cached per ring slot) and hand the
    // texture to the UI thread, which binds it and answers.
    let texture_sink = carried.texture.clone();
    let mut bound_rx: Option<oneshot::Receiver<Instant>> = None;
    if let Some(sink) = texture_sink.as_ref() {
        match carried.texture_for(sink, &leased) {
            Ok(texture) => {
                let (bound, rx) = oneshot::channel();
                (sink.deliver)(TextureFrame {
                    frame_id: leased.frame_id,
                    iosurface_id: leased.iosurface_id,
                    width: leased.width,
                    height: leased.height,
                    texture,
                    bound,
                });
                bound_rx = Some(rx);
            }
            Err(reason) => {
                if let Ok(mut t) = telemetry.lock() {
                    t.dropped += 1;
                    t.last_error = Some(format!("frame {}: {reason}", leased.frame_id));
                }
                config.logger.log(
                    Level::Warn,
                    &format!(
                        "[preview] texture import of frame {}: {reason}",
                        leased.frame_id
                    ),
                );
            }
        }
    }
    // The layer's half: the presenter draws into every attached layer and
    // answers once the GPU is done.
    let layer_reply = layer_present(carried, &leased);
    if bound_rx.is_none() && layer_reply.is_none() {
        // No sink: nothing to draw into; let the frame go.
        lease.release().await?;
        return Ok((None, None));
    }

    let layer_report = layer_reply.map(|reply| {
        tokio::task::block_in_place(|| {
            let initial = reply.recv_timeout(PRESENT_DEADLINE);
            await_layer(initial, &reply)
        })
    });
    let mut texture_bound_at: Option<Instant> = None;
    let mut next: Option<FrameReady> = None;
    if let Some(rx) = bound_rx {
        match tokio::time::timeout(PRESENT_DEADLINE, rx).await {
            Ok(Ok(at)) => texture_bound_at = Some(at),
            Ok(Err(_)) | Err(_) => {
                if let Ok(mut t) = telemetry.lock() {
                    t.dropped += 1;
                    t.last_error = Some(format!(
                        "the UI did not bind frame {} within {PRESENT_DEADLINE:?}",
                        leased.frame_id
                    ));
                }
            }
        }
        if texture_bound_at.is_some() {
            // The ring policy: the UI draws the bound frame on its next
            // tick; the lease goes once the next frame is announced (slot N
            // is drawn again at N+3) or the wait passes, and the device has
            // finished what it was given.
            if let Ok(Ok(())) =
                tokio::time::timeout(ring_wait(config.target_fps), frames.changed()).await
            {
                next = frames.borrow_and_update().clone();
            }
            if let Some(sink) = texture_sink.as_ref() {
                let device = sink.device.clone();
                let polled = tokio::task::block_in_place(|| {
                    device.poll(wgpu::PollType::wait_indefinitely())
                });
                if let Err(error) = polled {
                    config.logger.log(
                        Level::Warn,
                        &format!(
                            "[preview] device wait after frame {}: {error}",
                            leased.frame_id
                        ),
                    );
                }
            }
        }
    }
    let release_started = Instant::now();
    // The lease goes back with the next acquire (or now, on a backend that
    // cannot take it there).
    lease.done_presenting().await?;
    let held_ms = release_started
        .saturating_duration_since(leased.acquired_at)
        .as_secs_f64()
        * 1000.0;

    // A texture bind does not satisfy a deferred native layer.
    let (layer_committed, layer_record, retry) =
        layer_outcome(layer_report, &leased, config, telemetry, carried.stats.on);
    if texture_bound_at.is_some()
        && let Ok(mut t) = telemetry.lock()
    {
        t.texture_frames += 1;
    }
    finish_present(
        ready,
        config,
        telemetry,
        &mut carried.stats,
        last_presented,
        &leased,
        held_ms,
        layer_committed,
        texture_bound_at,
        layer_record,
    );
    Ok((next, retry))
}

enum LayerReply<T> {
    OnTime(T),
    /// A late report can still carry a deferred layer's wakeup. There is
    /// no report if the presenter disconnected.
    Missed(Option<T>),
}

/// Hold the lease until every command buffer sampling the surface has
/// completed or the presenter has disconnected. Missing the deadline
/// changes how we count the frame, never when we can release it.
fn await_layer<T>(initial: Result<T, RecvTimeoutError>, reply: &Receiver<T>) -> LayerReply<T> {
    match initial {
        Ok(report) => LayerReply::OnTime(report),
        Err(RecvTimeoutError::Timeout) => LayerReply::Missed(reply.recv().ok()),
        Err(RecvTimeoutError::Disconnected) => LayerReply::Missed(None),
    }
}

/// The layer's present of one leased frame: the presenter's answer, when a
/// presenter draws. Off macOS there is none.
#[cfg(target_os = "macos")]
fn layer_present(
    carried: &Carried,
    leased: &Leased,
) -> Option<std::sync::mpsc::Receiver<crate::macos::PresentReport>> {
    carried.presenter.as_ref().map(|presenter| {
        presenter.present_live(
            leased.frame_id,
            leased.iosurface_id,
            leased.width,
            leased.height,
        )
    })
}

#[cfg(not(target_os = "macos"))]
fn layer_present(_carried: &Carried, _leased: &Leased) -> Option<std::sync::mpsc::Receiver<()>> {
    None
}

#[cfg(not(target_os = "macos"))]
fn layer_outcome(
    _layer_report: Option<LayerReply<()>>,
    _leased: &Leased,
    _config: &FeedConfig,
    _telemetry: &Arc<Mutex<Telemetry>>,
    _record: bool,
) -> (
    Option<Instant>,
    Option<LayerFrameRecord>,
    Option<DisplayRetry>,
) {
    (None, None, None)
}

/// A draw can both commit on one layer and need a retry on another.
#[cfg(target_os = "macos")]
fn layer_outcome(
    layer_report: Option<LayerReply<crate::macos::PresentReport>>,
    leased: &Leased,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
    record: bool,
) -> (
    Option<Instant>,
    Option<LayerFrameRecord>,
    Option<DisplayRetry>,
) {
    let mut layer_committed: Option<Instant> = None;
    let mut layer_record: Option<LayerFrameRecord> = None;
    let mut retry = None;
    match layer_report {
        None => {}
        Some(LayerReply::Missed(late)) => {
            // A slow sibling can delay the report past the deadline even
            // when the deferred layer already has a slot available.
            retry = late.and_then(|report| report.retry);
            if let Ok(mut t) = telemetry.lock() {
                t.dropped += 1;
                t.last_error = Some(format!(
                    "the presenter did not answer for frame {} within {PRESENT_DEADLINE:?}",
                    leased.frame_id
                ));
            }
        }
        Some(LayerReply::OnTime(mut report)) => {
            retry = report.retry.take();
            if let Ok(mut t) = telemetry.lock() {
                t.import_counters = Some(report.counters);
            }
            if let ImportOutcome::Failed(reason) = &report.import {
                if let Ok(mut t) = telemetry.lock() {
                    t.dropped += 1;
                    t.last_error = Some(format!("frame {}: {reason}", leased.frame_id));
                }
                config.logger.log(
                    Level::Warn,
                    &format!("[preview] import of frame {}: {reason}", leased.frame_id),
                );
            } else if report.layers.is_empty() {
                // No layer attached, texture only, or all live layers busy.
                // An import without a draw is neither a present nor a failure.
            } else {
                layer_committed = report
                    .layers
                    .iter()
                    .filter(|layer| layer.failure.is_none())
                    .map(|layer| layer.committed_at)
                    .max();
                for layer in &report.layers {
                    if let Some(failure) = &layer.failure {
                        config.logger.log(
                            Level::Warn,
                            &format!(
                                "[preview] frame {} layer {}: {failure}",
                                leased.frame_id, layer.layer
                            ),
                        );
                    }
                }
                if layer_committed.is_some() {
                    if let Ok(mut t) = telemetry.lock() {
                        t.layer_presented += 1;
                    }
                    if record {
                        layer_record = Some(report.into_record());
                    }
                } else if let Ok(mut t) = telemetry.lock() {
                    t.dropped += 1;
                }
            }
        }
    }
    (layer_committed, layer_record, retry)
}

/// The frame counts as presented once either sink showed it; the layer's
/// commit is the cadence reference while it is up.
#[allow(clippy::too_many_arguments)]
fn finish_present(
    ready: &FrameReady,
    config: &FeedConfig,
    telemetry: &Arc<Mutex<Telemetry>>,
    stats: &mut Stats,
    last_presented: &mut Option<u64>,
    leased: &Leased,
    held_ms: f64,
    layer_committed: Option<Instant>,
    texture_bound_at: Option<Instant>,
    layer_record: Option<LayerFrameRecord>,
) {
    let committed_at = layer_committed.or(texture_bound_at);
    if let Some(committed_at) = committed_at {
        let previous = last_presented.replace(leased.frame_id);
        let mut proof: Option<(u64, f64)> = None;
        if let Ok(mut t) = telemetry.lock() {
            // Count a gap once, even if several attempts found the layer busy.
            if let Some(last) = previous {
                t.skipped += leased.frame_id.saturating_sub(last.saturating_add(1));
            }
            t.presented += 1;
            t.presented_frame_id = leased.frame_id;
            t.frame_width = leased.width;
            t.frame_height = leased.height;
            t.note_picture(committed_at, leased.frame_id, leased.held_total_ms);
            // S3.1b: source to present: the frame's age at the lease, then
            // the lease to the commit.
            if let Some(age) = leased.frame_age_ms {
                let lease_to_commit = committed_at
                    .saturating_duration_since(leased.acquired_at)
                    .as_secs_f64()
                    * 1000.0;
                t.note_latency(committed_at, age as f64 + lease_to_commit);
            }
            if let Some(revision) = leased.frame_scene_revision {
                t.presented_scene_revision = Some(revision);
                // The layout-intent proof: the committed scene is on screen.
                if let Some(commit) = t.last_scene_commit.as_mut()
                    && commit.on_screen_at.is_none()
                    && revision >= commit.revision
                {
                    commit.on_screen_at = Some(committed_at);
                    proof = commit.latency_ms().map(|ms| (commit.revision, ms));
                }
            }
        }
        if let Some((revision, ms)) = proof {
            config.logger.log(
                Level::Info,
                &format!(
                    "[preview] scene revision {revision} on screen {ms:.0} ms after its commit"
                ),
            );
        }
        if stats.on {
            stats.lease_held_ms.push(held_ms);
            stats.ready_to_commit_ms.push(
                committed_at
                    .saturating_duration_since(ready.received_at)
                    .as_secs_f64()
                    * 1000.0,
            );
            if let Some(record) = layer_record {
                stats.records.push(record);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #3114: the CPU ring names the app's own drawing on the sinks the
    /// feed configured, never the reader's telemetry (which may still name
    /// an earlier sink), so the backend never calls it the Electron proof
    /// surface; the native lease names nothing and claims its layer by
    /// presenting.
    #[test]
    fn create_names_the_apps_own_cpu_preview() {
        use videorc_protocol::{PreviewClientSurface, PreviewSurfaceBacking};
        let none = CpuSinks::default();
        assert_eq!(
            client_surface(FrameSource::CpuRing, &none),
            Some(PreviewClientSurface {
                transport: PreviewTransport::CpuSharedMemory,
                backing: PreviewSurfaceBacking::GpuiImage,
            })
        );
        let presenter = crate::gpui_image::Presenter::start();
        #[cfg(target_os = "linux")]
        let client = crate::CpuPresenterClient::Image(presenter.client());
        #[cfg(not(target_os = "linux"))]
        let client = presenter.client();
        let image = CpuSinks {
            texture: None,
            presenter: Some(client),
        };
        assert_eq!(
            client_surface(FrameSource::CpuRing, &image).map(|client| client.backing),
            Some(image.backing())
        );
        assert_eq!(client_surface(FrameSource::NativeLease, &image), None);
        // Linux's child surfaces are named by what the display server draws.
        #[cfg(target_os = "linux")]
        for backing in [
            crate::linux::Backing::WaylandSubsurface,
            crate::linux::Backing::X11ChildWindow,
        ] {
            let child = CpuSinks {
                texture: None,
                presenter: Some(crate::CpuPresenterClient::Child(
                    crate::linux::PresenterClient::for_test(backing),
                )),
            };
            assert_eq!(
                client_surface(FrameSource::CpuRing, &child),
                Some(PreviewClientSurface {
                    transport: PreviewTransport::CpuSharedMemory,
                    backing: backing.protocol(),
                })
            );
        }
    }

    /// A lease socket that answers like the backend's lease control
    /// (`handle_preview_frame_lease_control`): one lease per socket, busy
    /// while it is held. A `new_backend` takes a held lease back inside an
    /// acquire (`release`); an older one refuses that field as unknown
    /// (`deny_unknown_fields`: `invalid-params`).
    struct ScriptedLeaseSocket {
        new_backend: bool,
        held: std::sync::Mutex<Option<String>>,
        calls: std::sync::Mutex<Vec<(String, Value)>>,
    }

    impl ScriptedLeaseSocket {
        fn new(new_backend: bool) -> Self {
            Self {
                new_backend,
                held: std::sync::Mutex::new(None),
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }
    }

    fn leasable_frame() -> CompositorFrameReady {
        CompositorFrameReady {
            target_fps: 30,
            width: 64,
            height: 36,
            run_id: Some("run".to_string()),
            scene_revision: Some(1),
            frame_scene_revision: None,
            frames_rendered: 1,
            frame_age_ms: None,
            metal_target_iosurface_id: Some(7),
            metal_target_width: Some(64),
            metal_target_height: Some(36),
            held_total_ms: None,
            updated_at: "now".to_string(),
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_deferred_layer_keeps_its_wakeup_alongside_other_commits() {
        let mut lease = Lease::new(ScriptedLeaseSocket::new(true));
        let leased = lease.acquire(&leasable_frame()).await.unwrap().unwrap();
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let now = Instant::now();
        let slot = Arc::default();
        let report = |other_layer| crate::PresentReport {
            submission_id: crate::stats::SubmissionId::next(),
            frame_id: leased.frame_id,
            started_at: now,
            import: ImportOutcome::Cached,
            import_time: Duration::ZERO,
            counters: crate::stats::ImportCounters::new(3),
            layers: if other_layer {
                vec![crate::LayerPresent {
                    layer: 0,
                    drawable_wait: Duration::ZERO,
                    committed_at: now,
                    gpu_time: Duration::ZERO,
                    failure: None,
                }]
            } else {
                Vec::new()
            },
            retry: Some(DisplayRetry {
                slot: Arc::clone(&slot),
                deadline: now + Duration::from_secs(1),
            }),
            gpu_done_at: now,
        };
        for other_layer in [false, true] {
            let (commit, record, retry) = layer_outcome(
                Some(LayerReply::OnTime(report(other_layer))),
                &leased,
                &surface_config(),
                &telemetry,
                true,
            );
            assert_eq!(commit, other_layer.then_some(now));
            assert_eq!(record.is_some(), other_layer);
            assert!(Arc::ptr_eq(&retry.unwrap().slot, &slot));
            assert_eq!(telemetry.lock().unwrap().dropped, 0);
        }

        // Exercise the actual timeout and second receive. A late sibling
        // earns no commit credit, but its report still carries the wakeup.
        let (tx, rx) = std::sync::mpsc::channel();
        let initial = rx.recv_timeout(Duration::ZERO);
        tx.send(report(true)).unwrap();
        drop(tx);
        let reply = await_layer(initial, &rx);
        let late_telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let (commit, record, retry) = layer_outcome(
            Some(reply),
            &leased,
            &surface_config(),
            &late_telemetry,
            true,
        );
        assert!(commit.is_none() && record.is_none());
        assert!(Arc::ptr_eq(&retry.unwrap().slot, &slot));
        let t = late_telemetry.lock().unwrap();
        assert_eq!(t.dropped, 1);
        assert_eq!(t.layer_presented, 0);
    }

    #[tokio::test]
    async fn a_texture_commit_leaves_the_layer_retry_due_and_counts_the_gap_once() {
        let mut lease = Lease::new(ScriptedLeaseSocket::new(true));
        let mut leased = lease.acquire(&leasable_frame()).await.unwrap().unwrap();
        let now = Instant::now();
        let mut ready = FrameReady {
            frame: leasable_frame(),
            received_at: now,
        };
        ready.frame.frames_rendered = 4;
        leased.frame_id = 4;
        let retry = DisplayRetry {
            slot: Arc::default(),
            deadline: now + Duration::from_secs(1),
        };
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let mut last = Some(1);
        let mut stats = Stats::new(false);
        let mut finish = |last: &mut Option<u64>, layer, texture| {
            finish_present(
                &ready,
                &surface_config(),
                &telemetry,
                &mut stats,
                last,
                &leased,
                0.0,
                layer,
                texture,
                None,
            );
            telemetry.lock().unwrap().skipped
        };

        // No sink drew yet. Only the texture then commits, skipping 2 and 3.
        assert!(ready.needs_present(last, false, None));
        assert_eq!(finish(&mut last, None, None), 0);
        assert_eq!(last, Some(1));
        assert_eq!(finish(&mut last, None, Some(now)), 2);
        assert_eq!(last, Some(4));
        assert!(ready.needs_present(last, false, Some(&retry)));
        assert_eq!(finish(&mut last, Some(now), None), 2);
        assert!(!ready.needs_present(last, false, None));
        assert!(ready.needs_present(last, true, None));
    }

    #[tokio::test(start_paused = true)]
    async fn a_deferred_draw_retries_the_static_frame_or_uses_a_newer_event() {
        let ready = FrameReady {
            frame: leasable_frame(),
            received_at: Instant::now(),
        };
        let (sender, mut frames) = watch::channel(Some(ready.clone()));
        let retry = DisplayRetry {
            slot: Arc::default(),
            deadline: Instant::now() + Duration::from_secs(1),
        };
        // No frame event follows this last scene change.
        let mut waiting = Box::pin(next_frame(&mut frames, Some(&retry)));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        retry.slot.notify_one();
        let static_frame = tokio::time::timeout(Duration::from_millis(10), waiting)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(static_frame.frame.frames_rendered, 1);

        // A newer event must not wait for the display timeout.
        let mut newer = ready;
        newer.frame.frames_rendered = 2;
        sender.send(Some(newer)).unwrap();
        let next = tokio::time::timeout(
            Duration::from_millis(10),
            next_frame(&mut frames, Some(&retry)),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(next.frame.frames_rendered, 2);
        assert!(!frames.has_changed().unwrap());
    }

    impl LeaseSocket for ScriptedLeaseSocket {
        async fn request(
            &self,
            method: &str,
            params: Value,
        ) -> std::result::Result<Value, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), params.clone()));
            let mut held = self.held.lock().unwrap();
            match method {
                "preview.surface.frame.acquire" => {
                    if let Some(release) = params.get("release") {
                        if !self.new_backend {
                            return Err(RpcError::new(
                                method,
                                "invalid-params",
                                "Invalid preview frame acquire parameters.",
                            ));
                        }
                        if held.as_deref() == release.as_str() {
                            *held = None;
                        }
                    }
                    if held.is_some() {
                        return Err(RpcError::new(
                            method,
                            "preview-frame-busy",
                            "Release the outstanding preview frame first.",
                        ));
                    }
                    *held = params["leaseId"].as_str().map(str::to_string);
                    Ok(serde_json::to_value(leasable_frame()).unwrap())
                }
                "preview.surface.frame.release" => {
                    let matches = held.as_deref() == params["leaseId"].as_str();
                    if matches {
                        *held = None;
                    }
                    Ok(json!(matches))
                }
                _ => Err(RpcError::new(method, "unknown-method", "")),
            }
        }

        async fn close(&self) {}

        fn is_open(&self) -> bool {
            true
        }
    }

    fn methods(calls: &[(String, Value)]) -> Vec<&str> {
        calls
            .iter()
            .map(|(method, params)| match method.as_str() {
                "preview.surface.frame.acquire" if params.get("release").is_some() => {
                    "acquire+release"
                }
                "preview.surface.frame.acquire" => "acquire",
                "preview.surface.frame.release" => "release",
                other => other,
            })
            .collect()
    }

    /// On a backend that takes it, each presented frame's lease goes back
    /// inside the next acquire: one message per frame, never busy.
    #[tokio::test]
    async fn a_new_backend_takes_each_lease_back_inside_the_next_acquire() {
        let mut lease = Lease::new(ScriptedLeaseSocket::new(true));
        let ready = leasable_frame();
        for _ in 0..10 {
            assert!(lease.acquire(&ready).await.unwrap().is_some());
            lease.done_presenting().await.unwrap();
        }
        let calls = lease.socket.calls();
        let mut expected = vec!["acquire"];
        expected.extend(std::iter::repeat_n("acquire+release", 9));
        assert_eq!(methods(&calls), expected);
        // Each carried release names the lease the acquire before took.
        for pair in calls.windows(2) {
            assert_eq!(pair[1].1["release"], pair[0].1["leaseId"]);
        }
        // Stopping gives the last one back the plain way.
        lease.release().await.unwrap();
        assert_eq!(lease.socket.held.lock().unwrap().clone(), None);
        assert!(lease.fold_release);
    }

    /// An older backend refuses `release` inside an acquire: the lease it
    /// still holds is released the old way, the acquire goes again, and the
    /// socket releases each lease separately from then on.
    #[tokio::test]
    async fn an_older_backend_gets_a_separate_release_after_the_first_refusal() {
        let mut lease = Lease::new(ScriptedLeaseSocket::new(false));
        let ready = leasable_frame();
        for _ in 0..3 {
            assert!(lease.acquire(&ready).await.unwrap().is_some());
            lease.done_presenting().await.unwrap();
        }
        assert!(!lease.fold_release);
        assert_eq!(
            methods(&lease.socket.calls()),
            [
                "acquire",
                // Refused (`invalid-params`), then the old way.
                "acquire+release",
                "release",
                "acquire",
                "release",
                "acquire",
                "release",
            ]
        );
        assert_eq!(lease.socket.held.lock().unwrap().clone(), None);
    }

    /// Health calls the Preview slow above one and a half frame times (50 ms at
    /// 30 fps), and reads the gaps this presenter reports.
    #[test]
    fn a_held_picture_is_no_slow_frame_but_a_stall_is() {
        const FRAME_MS: u64 = 33;
        // Pictures shown at these gaps, each after the one before was held.
        let report = |shown: &mut dyn Iterator<Item = (u64, u32)>| {
            let mut t = Telemetry::default();
            let mut at = Instant::now();
            let mut held_total_ms = 0;
            t.note_picture(at, 0, Some(held_total_ms));
            for (picture, (gap_ms, held_ms)) in (1..).zip(shown) {
                at += Duration::from_millis(gap_ms);
                held_total_ms += held_ms;
                t.note_picture(at, picture, Some(held_total_ms));
            }
            let params = t.present_params();
            (params.interval_p95_ms.unwrap(), params.present_fps.unwrap())
        };
        let quiet = |(p95, fps): (f64, f64)| p95 <= 50.0 && fps >= 27.0;

        // A still screen: one picture a second, on purpose.
        let still = report(&mut (0..60).map(|_| (1_000, 967)));
        assert!(quiet(still), "{still:?}");
        // It starts to move, with no blind spell after the hold.
        let moves = report(&mut (0..60).map(|n| if n < 9 { (1_000, 967) } else { (FRAME_MS, 0) }));
        assert!(quiet(moves), "{moves:?}");
        // A source at half the rate: every other tick is held.
        let half = report(&mut (0..60).map(|_| (2 * FRAME_MS, 33)));
        assert!(quiet(half), "{half:?}");

        // The app stalls for 150 ms at a time (the Mac check of #3312), on a
        // moving source with a held tick now and then, and at half the rate.
        for held_ms in [0, 33, 66] {
            let paused = report(&mut (0..60).map(|_| (183, held_ms)));
            assert!(paused.0 > 100.0 && !quiet(paused), "{paused:?}");
        }
        // Four window swaps, each with a real gap, and then a still window: the
        // gaps leave the rate after a few seconds, not after 240 pictures. A
        // still window shows one a second, so that took minutes.
        let swaps = |still: usize| {
            report(&mut (0..240 + still).map(|n| match n {
                n if n >= 240 => (1_000, 967),
                n if n % 60 == 59 => (900, 0),
                _ => (FRAME_MS, 0),
            }))
        };
        assert!(!quiet(swaps(1)), "{:?}", swaps(1));
        for still in [9, 25, 120, 239] {
            assert!(quiet(swaps(still)), "{still}: {:?}", swaps(still));
        }
        // One late picture on a still screen is no slow display either.
        let late = report(&mut (0..60).map(|n| (if n == 55 { 1_150 } else { 1_000 }, 967)));
        assert!(quiet(late), "{late:?}");

        // It stalls right after a long hold.
        let after = report(&mut (0..60).map(|n| if n < 20 { (1_000, 967) } else { (183, 0) }));
        assert!(!quiet(after), "{after:?}");
        // The app shows one in four of a still screen's pictures: the held time
        // of the three it missed comes off, the frames it missed do not.
        let misses = report(&mut (0..60).map(|_| (4_000, 3_868)));
        assert!(!quiet(misses), "{misses:?}");
        // The compositor stalls: no picture comes, and none was held.
        let stalled = report(&mut (0..60).map(|_| (1_000, 0)));
        assert!(!quiet(stalled), "{stalled:?}");

        // A held picture shown again every 33 ms (a resize): the hold covers
        // those, so a stall before the next picture still shows.
        let mut t = Telemetry::default();
        let mut at = Instant::now();
        for picture in 0..4 {
            let held_total_ms = picture as u32 * 967;
            t.note_picture(at, picture, Some(held_total_ms));
            for _ in 0..9 {
                at += Duration::from_millis(33);
                t.note_picture(at, picture, Some(held_total_ms));
            }
            at += Duration::from_millis(703 + 150);
        }
        let stalls = t.own_gaps;
        let slow = stalls.iter().filter(|gap| **gap > 50.0).count();
        assert_eq!(slow, 3, "{stalls:?}");
    }

    /// A Preview opened on a still screen and resized 800 ms into a held second:
    /// the same picture is shown again, and that wait was no slow frame. The same
    /// steps are in `native-preview-present-metrics.test.ts`.
    #[test]
    fn a_held_picture_shown_again_is_no_slow_frame() {
        for pictures in 1..=30 {
            let mut t = Telemetry::default();
            let mut at = Instant::now();
            t.note_picture(at, 0, Some(0));
            for picture in 1..=pictures {
                let held_total_ms = picture as u32 * 967;
                t.note_picture(
                    at + Duration::from_millis(800),
                    picture - 1,
                    Some(held_total_ms - 967),
                );
                let resized = t.present_params().interval_p95_ms;
                assert!(
                    resized.is_none_or(|p95| p95 <= 50.0),
                    "{pictures}: {resized:?}"
                );
                at += Duration::from_millis(1_000);
                t.note_picture(at, picture, Some(held_total_ms));
                let next = t.present_params().interval_p95_ms.unwrap();
                assert!(next <= 50.0, "{pictures}: {next}");
            }
        }
    }

    /// A still scene starts to move, and the first moving picture is replaced
    /// before the app shows it. That picture says how long the still one was
    /// held; lost with it, that second read "Slow display" for eight more. The
    /// same steps are in `native-preview-present-metrics.test.ts`.
    #[test]
    fn a_skipped_picture_takes_no_held_time_with_it() {
        for still in [2, 8, 30] {
            let mut t = Telemetry::default();
            let mut at = Instant::now();
            let mut held_total_ms = 0;
            t.note_picture(at, 0, Some(held_total_ms));
            for picture in 1..=still {
                at += Duration::from_millis(1_000);
                held_total_ms += 967;
                t.note_picture(at, picture, Some(held_total_ms));
            }
            // It moves after most of a second. Nobody shows that picture.
            at += Duration::from_millis(900);
            held_total_ms += 867;
            for picture in still + 2..still + 200 {
                at += Duration::from_millis(33);
                t.note_picture(at, picture, Some(held_total_ms));
                let fps = t.present_params().present_fps.unwrap();
                assert!(fps >= 27.0, "{still} s still, picture {picture}: {fps}");
            }
            // One skipped picture is one late frame, no more.
            let longest = t.own_gaps.iter().copied().fold(0.0, f64::max);
            assert!((longest - 66.0).abs() < 1.0, "{still} s still: {longest}");
        }
    }

    /// The backend starts again and counts from nothing: all its total was held
    /// since the last picture shown.
    #[test]
    fn a_new_backend_counts_its_held_time_from_nothing() {
        let mut t = Telemetry::default();
        let at = Instant::now();
        t.note_picture(at, 900, Some(60_000));
        t.note_picture(at + Duration::from_millis(500), 1, Some(467));
        t.note_picture(at + Duration::from_millis(1_500), 2, Some(467 + 967));
        assert_eq!(t.own_gaps, [33.0, 33.0]);
    }

    /// A Windows recording shows its own pictures, which say nothing of a hold.
    /// After Stop the compositor's last one is back, with the total it had: a
    /// stall right then still shows, and so it does when the app opened during
    /// the recording. The same steps are in
    /// `native-preview-present-metrics.test.ts`.
    #[test]
    fn a_picture_that_says_no_hold_hides_no_stall_after_it() {
        for before in [Some(60_000), None] {
            let mut t = Telemetry::default();
            let mut at = Instant::now();
            let mut show = |picture, gap_ms, held_total_ms| {
                at += Duration::from_millis(gap_ms);
                t.note_picture(at, picture, held_total_ms);
            };
            show(1, 0, before);
            show(2, 33, None);
            show(3, 33, None);
            show(4, 5_000, Some(60_000));
            // Held again, and then a new backend.
            show(5, 1_000, Some(60_967));
            show(6, 33, Some(0));
            assert_eq!(t.own_gaps, [33.0, 33.0, 5_000.0, 33.0, 33.0], "{before:?}");
        }
    }

    /// A window closed for 15 s and then a still one: Health said "App busy" for
    /// minutes. The same steps are in `native-preview-present-metrics.test.ts`.
    #[test]
    fn a_closed_window_keeps_the_app_busy_only_until_the_next_one_shows() {
        let mut t = Telemetry::default();
        let mut at = Instant::now();
        // (gap to the picture before, its age), ms; the P95 and the age reported.
        let mut show = |gap_ms: u64, age_ms: f64| {
            at += Duration::from_millis(gap_ms);
            t.note_latency(at, age_ms);
            let params = t.present_params();
            (
                params.input_to_present_latency_p95_ms.unwrap(),
                params.input_to_present_latency_ms.unwrap(),
            )
        };
        for _ in 0..300 {
            assert_eq!(show(33, 12.0), (12, 12));
        }
        // Closed: the last capture again each second. Busy at once by its age,
        // and by the P95 too when it lasts, as for a capture that hangs.
        for second in 1..=15 {
            let (_, age) = show(1_000, 12.0 + f64::from(second) * 1_000.0);
            assert!(age > 150, "{second} s closed, but {age} ms");
        }
        assert!(show(1_000, 16_012.0).0 > 1_000, "a hung source stays busy");
        // The new window: quiet from its first picture on, though it is still.
        for picture in 0..300 {
            let (p95, age) = show(if picture == 0 { 400 } else { 1_000 }, 20.0);
            assert!(p95 <= 50 && age <= 150, "{picture}: {p95} ms, {age} ms");
        }
        // An app that is late with new captures is still busy, also when it is
        // on time now and then.
        for n in 0..60 {
            show(183, if n % 4 == 3 { 20.0 } else { 170.0 });
        }
        assert_eq!(show(183, 20.0), (170, 20));
        // And after a source that went quiet, its late pictures count again.
        show(1_000, 1_170.0);
        assert_eq!(show(183, 170.0), (170, 170));
        // One picture in ten is suddenly late, by more than the time since the
        // one before it: no repeat, so they all count.
        for n in 0..240 {
            show(33, if n % 10 == 5 { 200.0 } else { 20.0 });
        }
        assert_eq!(show(33, 20.0), (200, 20));
        // On time again, then closed on a busy computer: each lease's answer
        // takes a little longer or shorter.
        for _ in 0..240 {
            show(33, 20.0);
        }
        for second in 1..=15 {
            let jitter = if second % 2 == 0 { 30.0 } else { 0.0 };
            show(1_000, 20.0 + jitter + f64::from(second) * 1_000.0);
        }
        assert_eq!(show(400, 20.0), (20, 20));
    }

    /// The same rows are in `native-preview-present-metrics.test.ts`: Health
    /// must read the same in both apps. Each run is pictures of (count, hold,
    /// rest of the gap), ms.
    #[test]
    fn the_rate_reads_the_same_in_both_apps() {
        type Run = (u32, u32, u64);
        let rate = |target_fps, redrawn: bool, runs: &[Run]| {
            let mut t = Telemetry::default();
            t.note_frame_ready(&CompositorFrameReady {
                target_fps,
                ..leasable_frame()
            });
            let mut at = Instant::now();
            let mut picture = 0;
            let mut held_total_ms = 0;
            t.note_picture(at, picture, Some(held_total_ms));
            for (count, held_ms, own_ms) in runs {
                for _ in 0..*count {
                    if redrawn {
                        t.note_picture(
                            at + Duration::from_millis(10),
                            picture,
                            Some(held_total_ms),
                        );
                    }
                    at += Duration::from_millis(u64::from(*held_ms) + own_ms);
                    picture += 1;
                    held_total_ms += held_ms;
                    t.note_picture(at, picture, Some(held_total_ms));
                }
            }
            t.present_params().present_fps.unwrap()
        };
        let rows: [(&str, u32, bool, &[Run], f64); 6] = [
            (
                "a slow display while a resize shows each picture again",
                30,
                true,
                &[(4, 967, 48)],
                20.83,
            ),
            ("pictures a little early", 60, false, &[(8, 983, 1)], 60.96),
            (
                "early pictures and one hitch",
                60,
                false,
                &[(4, 983, 0), (2, 983, 17), (1, 983, 300)],
                58.19,
            ),
            (
                "half of the pictures late",
                30,
                false,
                &[(4, 967, 33), (4, 967, 183)],
                5.85,
            ),
            (
                "a hitch just under eight seconds ago",
                60,
                false,
                &[(1, 0, 900), (480, 0, 16)],
                56.06,
            ),
            (
                "a hitch more than eight seconds ago",
                60,
                false,
                &[(1, 0, 900), (520, 0, 16)],
                62.5,
            ),
        ];
        for (name, target_fps, redrawn, runs, fps) in rows {
            let read = rate(target_fps, redrawn, runs);
            assert!((read - fps).abs() < 0.05, "{name}: {read}");
        }
    }

    #[test]
    fn telemetry_reports_the_native_route_and_its_cadence() {
        let mut t = Telemetry::default();
        let t0 = Instant::now();
        for i in 0..10u64 {
            t.note_commit(t0 + Duration::from_millis(i * 16));
            t.presented += 1;
            t.presented_frame_id = 100 + i;
        }
        t.frames_rendered = 112;
        let params = t.present_params();
        assert_eq!(params.transport, Some(PreviewTransport::NativeSurface));
        assert_eq!(
            params.backing,
            Some(videorc_protocol::PreviewSurfaceBacking::CaMetalLayer)
        );
        assert_eq!(params.presented_frame_id, Some(109));
        assert_eq!(params.compositor_frame_lag, Some(3));
        assert!(params.source_pixels_present);
        let fps = params.present_fps.unwrap();
        assert!((fps - 62.5).abs() < 0.1, "{fps}");
        assert_eq!(params.interval_p95_ms, Some(16.0));
        // The backend reads these params back as they went out.
        let wire = serde_json::to_value(&params).unwrap();
        let back: PreviewSurfacePresentParams = serde_json::from_value(wire).unwrap();
        assert_eq!(back, params);
    }

    /// Plan 272: on a still screen the ring's writer leaves out the pictures
    /// that look like the one before. The app is not behind by those, or
    /// Health would call it busy (from 3 frames); it is by a picture that
    /// waits to be shown.
    #[test]
    fn pictures_left_out_because_nothing_changed_are_no_lag() {
        let mut writer = videorc_preview_ring::RingWriter::create(961, 2, 2, 3).expect("ring");
        let reader = videorc_preview_ring::RingReader::open(writer.handle()).unwrap();
        let ring = Arc::new(reader);
        let mut t = Telemetry {
            cpu_route: true,
            ..Telemetry::default()
        };
        let mut show = |t: &mut Telemetry, sequence| {
            let frame_id = writer.begin().unwrap().publish(sequence, 0);
            t.note_cpu_frame(sequence, None, None, true);
            t.cpu_ring_frame = Some(CpuRingFrame {
                ring: Arc::downgrade(&ring),
                frame_id,
            });
        };
        let lag = |t: &Telemetry| t.present_params().compositor_frame_lag;
        show(&mut t, 100);
        t.frames_rendered = 127;
        assert_eq!(lag(&t), Some(27), "nobody said these look the same");
        writer.note_held(127);
        assert_eq!(lag(&t), Some(0));
        t.frames_rendered = 132;
        assert_eq!(lag(&t), Some(5), "the writer itself is behind");

        // A changed picture is there and the app has not shown it.
        writer.begin().unwrap().publish(133, 0);
        writer.note_held(140);
        t.frames_rendered = 140;
        assert_eq!(lag(&t), Some(40));
        drop(ring);
        assert_eq!(lag(&t), Some(40), "the ring is gone");
    }

    #[test]
    fn cpu_reports_advance_across_producer_handoffs_and_keep_exact_source_evidence() {
        let mut t = Telemetry {
            cpu_route: true,
            frames_rendered: 2003,
            ..Telemetry::default()
        };
        t.note_cpu_frame(2000, Some(41), None, true);
        let idle = t.present_params();
        assert_eq!(idle.compositor_frame_lag, Some(3));
        assert!(idle.source_pixels_present);

        t.note_cpu_frame(2, None, Some(false), true);
        let session = t.present_params();
        assert!(session.presented_frame_id > idle.presented_frame_id);
        assert!(session.compositor_frame_lag.is_none());
        assert!(!session.source_pixels_present);
        assert_eq!(t.presented_scene_revision, None);

        // A kick re-presents the same lease without producing another frame.
        t.note_cpu_frame(2, None, Some(false), false);
        assert_eq!(
            t.present_params().presented_frame_id,
            session.presented_frame_id
        );
        t.note_cpu_frame(2, Some(42), None, true);
        let resumed = t.present_params();
        assert!(resumed.presented_frame_id > session.presented_frame_id);
        assert!(resumed.source_pixels_present);
        assert_eq!(t.presented_scene_revision, Some(42));

        let wire = serde_json::to_value(&resumed).unwrap();
        let reported: PreviewSurfacePresentParams = serde_json::from_value(wire).unwrap();
        assert_eq!(reported.presented_frame_id, resumed.presented_frame_id);
    }

    #[test]
    fn the_first_cpu_report_is_newer_than_the_adopted_surfaces_last_frame() {
        let telemetry = Arc::new(Mutex::new(Telemetry {
            cpu_route: true,
            ..Telemetry::default()
        }));
        let surface: PreviewSurfaceStatus = serde_json::from_value(json!({
            "state": "live",
            "source": "screen",
            "transport": "cpu-shared-memory",
            "targetFps": 30,
            "width": 640,
            "height": 360,
            "framesRendered": 855,
            "presentedFrameId": 8000,
            "updatedAt": "2026-12-02T00:00:00Z",
        }))
        .unwrap();
        set_surface(&telemetry, &surface);
        let mut t = telemetry.lock().unwrap();
        assert_eq!(t.present_params().presented_frame_id, None);
        t.note_cpu_frame(1, Some(41), Some(true), true);
        let report = t.present_params();
        assert_eq!(report.presented_frame_id, Some(8001));
    }

    /// #3113: a 10 fps Preview after a 40 s rest read 1 fps; a new
    /// surface's window counts only its own frames.
    #[test]
    fn a_new_surface_rates_only_its_own_frames() {
        let start = Instant::now();
        let mut t = Telemetry::default();
        for frame in 0..200_u64 {
            t.note_commit(start + Duration::from_millis(33 * frame));
        }
        // The feed rested 40 s, then a new surface shows 10 fps.
        let resumed = start + Duration::from_millis(33 * 200) + Duration::from_secs(40);
        let mut stale = t.clone();
        t.restart_commit_window();
        for frame in 0..30_u64 {
            let at = resumed + Duration::from_millis(100 * frame);
            t.note_commit(at);
            stale.note_commit(at);
        }
        let fps = t.present_fps().unwrap();
        assert!((fps - 10.0).abs() < 0.01, "{fps}");
        let p95 = t.commit_interval().p95.unwrap();
        assert!((p95 - 100.0).abs() < 1.0, "{p95}");
        // Without the restart the rest is counted as frames' time.
        assert!(stale.present_fps().unwrap() < 5.0);
        let params = t.present_params();
        assert!(params.present_fps.is_some_and(|fps| fps > 9.9));
    }

    /// A control socket that answers `preview.surface.create` with `state`
    /// and keeps what it was asked.
    struct ScriptedControlSocket {
        state: &'static str,
        asked: Mutex<Option<Value>>,
    }

    impl ScriptedControlSocket {
        fn answering(state: &'static str) -> Self {
            Self {
                state,
                asked: Mutex::new(None),
            }
        }
    }

    impl LeaseSocket for ScriptedControlSocket {
        async fn request(
            &self,
            method: &str,
            params: Value,
        ) -> std::result::Result<Value, RpcError> {
            assert_eq!(method, "preview.surface.create");
            *self.asked.lock().unwrap() = Some(params);
            Ok(json!({
                "state": self.state,
                "source": "screen",
                "transport": "cpu-shared-memory",
                "targetFps": 30,
                "width": 640,
                "height": 360,
                "framesRendered": 0,
                "updatedAt": "2026-12-16T00:00:00Z",
            }))
        }
        async fn close(&self) {}
        fn is_open(&self) -> bool {
            true
        }
    }

    fn surface_config() -> FeedConfig {
        let (_scene, rx) = watch::channel(None);
        FeedConfig {
            frame_source: FrameSource::CpuRing,
            scene: SceneFeed::following(rx),
            source: PreviewSurfaceSource::Screen,
            target_fps: 30,
            record_stats: false,
            logger: Logger::silent(),
        }
    }

    /// A control socket whose `compositor.status` names `revision`.
    struct CompositorSocket {
        revision: Option<u64>,
        asked: std::sync::atomic::AtomicUsize,
    }

    impl LeaseSocket for CompositorSocket {
        async fn request(
            &self,
            method: &str,
            _params: Value,
        ) -> std::result::Result<Value, RpcError> {
            assert_eq!(method, "compositor.status");
            self.asked
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut status = json!({
                "state": "live",
                "targetFps": 30,
                "width": 1920,
                "height": 1080,
                "framesRendered": 3,
                "repeatedFrames": 0,
                "droppedFrames": 0,
                "updatedAt": "2026-12-30T00:00:00Z",
            });
            if let Some(revision) = self.revision {
                status["sceneRevision"] = json!(revision);
                status["frameSceneRevision"] = json!(revision);
            }
            Ok(status)
        }
        async fn close(&self) {}
        fn is_open(&self) -> bool {
            true
        }
    }

    /// #3622: a Clips buffer took the engine's slot before the Studio's first
    /// scene landed. The buffer's scene is the app's then, so the first-frame
    /// contract can be met while the buffer (or the recording that takes it
    /// over) runs. A scene the app already knows is never replaced here.
    #[tokio::test]
    async fn a_refused_first_scene_takes_the_sessions_revision() {
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let socket = |revision| CompositorSocket {
            revision,
            asked: Default::default(),
        };

        let unknown = socket(None);
        adopt_session_scene_if_unknown(&unknown, &surface_config(), &telemetry).await;
        assert_eq!(telemetry.lock().unwrap().renderer_scene_revision, None);

        let session = socket(Some(42));
        adopt_session_scene_if_unknown(&session, &surface_config(), &telemetry).await;
        {
            let t = telemetry.lock().unwrap();
            assert_eq!(t.renderer_scene_revision, Some(42));
            assert_eq!(t.compositor_scene_revision, Some(42));
            assert_eq!(t.compositor_frame_scene_revision, Some(42));
        }

        let newer = socket(Some(43));
        adopt_session_scene_if_unknown(&newer, &surface_config(), &telemetry).await;
        assert_eq!(
            newer.asked.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "not even asked"
        );
        assert_eq!(telemetry.lock().unwrap().renderer_scene_revision, Some(42));
    }

    /// #3113: the telemetry outlives a connection. A session's first
    /// surface, made after the backend came back, is rated over its own
    /// frames: not the frames before the disconnect, nor the time offline.
    /// The count of frames presented carries on. The same create names the
    /// surface the app draws on (#3114), from the sinks configured now.
    #[tokio::test]
    async fn a_surface_made_after_a_reconnect_rates_only_its_own_frames() {
        let start = Instant::now();
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        {
            let mut t = telemetry.lock().unwrap();
            for frame in 0..200_u64 {
                t.note_commit(start + Duration::from_millis(33 * frame));
            }
            t.presented = 200;
            assert!(t.present_fps().unwrap() > 29.0);
        }
        // The backend was gone 40 s; the new session creates its surface.
        let reconnected = start + Duration::from_millis(33 * 200) + Duration::from_secs(40);
        let control = ScriptedControlSocket::answering("live");
        let status = create_surface(
            &control,
            &surface_config(),
            &default_bounds(),
            &CpuSinks::default(),
            &telemetry,
        )
        .await
        .unwrap();
        assert_eq!(status.state, PreviewSurfaceState::Live);
        assert_eq!(
            control.asked.lock().unwrap().as_ref().unwrap()["clientSurface"],
            json!({ "transport": "cpu-shared-memory", "backing": "gpui-image" })
        );
        let mut t = telemetry.lock().unwrap();
        assert!(t.surface_live);
        assert_eq!(t.present_fps(), None, "no frame of the new surface yet");
        assert_eq!(t.presented, 200, "the frames presented carry on");
        for frame in 0..30_u64 {
            t.note_commit(reconnected + Duration::from_millis(100 * frame));
        }
        let fps = t.present_fps().unwrap();
        assert!((fps - 10.0).abs() < 0.01, "{fps}");
        let p95 = t.commit_interval().p95.unwrap();
        assert!((p95 - 100.0).abs() < 1.0, "{p95}");
    }

    /// A create the backend answers with no live surface fails, and the
    /// window of the frames before it is kept.
    #[tokio::test]
    async fn a_surface_that_is_not_live_keeps_the_rate_window() {
        let start = Instant::now();
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        {
            let mut t = telemetry.lock().unwrap();
            for frame in 0..30_u64 {
                t.note_commit(start + Duration::from_millis(100 * frame));
            }
        }
        let refused = create_surface(
            &ScriptedControlSocket::answering("failed"),
            &surface_config(),
            &default_bounds(),
            &CpuSinks::default(),
            &telemetry,
        )
        .await;
        assert!(refused.is_err());
        assert!(telemetry.lock().unwrap().present_fps().is_some());
    }

    #[test]
    fn present_params_carry_the_presenters_import_counters() {
        let mut t = Telemetry::default();
        let none = t.present_params();
        assert_eq!(none.native_preview_iosurface_import_live_count, None);
        assert_eq!(none.native_preview_iosurface_import_ceiling, Some(3));
        let mut counters = crate::stats::ImportCounters::new(3);
        counters.record_import(0, 1);
        counters.record_import(0, 2);
        counters.record_import(0, 3);
        counters.record_import(1, 3);
        t.import_counters = Some(counters);
        let params = t.present_params();
        assert_eq!(params.native_preview_iosurface_import_live_count, Some(3));
        assert_eq!(params.native_preview_iosurface_import_peak_count, Some(3));
        assert_eq!(params.native_preview_iosurface_import_ceiling, Some(3));
    }

    #[test]
    fn an_empty_telemetry_claims_no_frame() {
        let params = Telemetry::default().present_params();
        assert_eq!(params.presented_frame_id, None);
        assert_eq!(params.present_fps, None);
        assert!(!params.source_pixels_present);
    }

    #[test]
    fn the_ring_wait_is_three_frame_periods_within_its_bounds() {
        assert_eq!(ring_wait(60), Duration::from_millis(50));
        assert_eq!(ring_wait(30), Duration::from_millis(100));
        assert_eq!(ring_wait(10), Duration::from_millis(250));
        assert_eq!(ring_wait(0), Duration::from_millis(250));
    }

    fn scene(preset: videorc_protocol::LayoutPreset) -> SceneConfigParams {
        let mut params: SceneConfigParams = serde_json::from_value(json!({
            "sources": {"testPattern": true},
            "layout": {
                "layoutPreset": "screen-only", "cameraTransformMode": "preset",
                "cameraTransform": null, "cameraCorner": "bottom-right",
                "cameraSize": "medium", "cameraShape": "rectangle", "cameraMargin": 32,
                "cameraFit": "fill", "cameraMirror": false, "cameraZoom": 100,
                "cameraOffsetX": 0, "cameraOffsetY": 0, "sideBySideSplit": "70-30",
                "sideBySideCameraSide": "right"
            }
        }))
        .unwrap();
        params.layout.layout_preset = preset;
        params
    }

    #[test]
    fn resume_retries_until_scene_and_ring_are_ready() {
        let mut startup = SurfaceStartup::start(true, true);
        let failed_at = tokio::time::Instant::now();
        startup.scene_result(StartupScene::Failed, SURFACE_RETRY_DELAY);
        assert!(startup.scene_due.unwrap() >= failed_at + SURFACE_RETRY_DELAY);
        assert!(startup.ring_request().is_none());

        startup.scene_result(StartupScene::Ready, SURFACE_RETRY_DELAY);
        assert!(startup.scene_due.is_none());
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Open, _))
        ));

        startup.ring_result(RingOpen::Failed);
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Open, _))
        ));

        startup.ring_result(RingOpen::Waiting);
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Status, _))
        ));
        startup.ring_result(RingOpen::Failed);
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Status, _))
        ));

        startup.ring_result(RingOpen::Ready);
        assert!(startup.ring_request().is_none());
    }

    #[test]
    fn a_superseded_startup_scene_retries_while_the_cpu_ring_shows_the_session() {
        let mut startup = SurfaceStartup::start(true, true);
        assert!(!startup.can_present());
        assert!(startup.ring_request().is_none());

        let refused_at = tokio::time::Instant::now();
        let retry_delay = Duration::from_secs(1);
        startup.scene_result(StartupScene::SessionOwned, retry_delay);
        assert!(
            startup.can_present(),
            "native presentation must stay live while a session owns the scene"
        );
        let scene_due = startup
            .scene_due
            .expect("the refused scene will be retried");
        assert!(scene_due >= refused_at + retry_delay);
        let (RingRequest::Open, open_due) = startup.ring_request().unwrap() else {
            panic!("the recording's ring should open");
        };
        assert!(open_due <= refused_at);

        startup.ring_result(RingOpen::Waiting);
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Status, _))
        ));
        assert_eq!(startup.scene_due, Some(scene_due));

        startup.ring_result(RingOpen::Ready);
        assert!(startup.ring_request().is_none());
        assert_eq!(startup.scene_due, Some(scene_due));

        // A real commit failure closes the presentation gate again.
        startup.scene_result(StartupScene::Failed, SURFACE_RETRY_DELAY);
        assert!(!startup.can_present());
        assert!(startup.scene_due.is_some());

        startup.scene_result(StartupScene::Ready, Duration::ZERO);
        assert!(startup.can_present());
        assert!(startup.scene_due.is_none());
    }

    /// #3016 follow-up: a recreated surface whose scene commit keeps failing
    /// (not superseded) still presents once the hold's deadline passes, on
    /// every platform, and says so once.
    #[test]
    fn a_scene_commit_that_keeps_failing_still_presents_after_the_hold_deadline() {
        assert!(STARTUP_SCENE_HOLD_LIMIT >= Duration::from_secs(1));
        assert!(STARTUP_SCENE_HOLD_LIMIT <= Duration::from_secs(2));

        let created_at = tokio::time::Instant::now();
        let mut startup = SurfaceStartup::start(true, true);
        let deadline = startup.hold_deadline().expect("a pending scene holds");
        assert!(deadline >= created_at + STARTUP_SCENE_HOLD_LIMIT);

        startup.scene_result(StartupScene::Failed, SURFACE_RETRY_DELAY);
        assert!(!startup.can_present());
        assert!(startup.ring_request().is_none());
        assert!(
            !startup.lapse_hold(deadline - Duration::from_millis(1)),
            "the hold keeps frames back until its deadline"
        );
        assert!(!startup.can_present());

        assert!(
            startup.lapse_hold(deadline),
            "the hold ends at its deadline"
        );
        assert!(startup.can_present());
        assert!(
            matches!(startup.ring_request(), Some((RingRequest::Open, _))),
            "the ring opens once the hold ends"
        );
        assert!(startup.hold_deadline().is_none());
        assert!(
            !startup.lapse_hold(deadline + Duration::from_secs(5)),
            "the hold ends (and is logged) once"
        );

        // The commit keeps retrying, and keeps failing: frames still present.
        startup.scene_result(StartupScene::Failed, SURFACE_RETRY_DELAY);
        assert!(startup.can_present());
        assert!(startup.scene_due.is_some(), "the scene is still retried");

        // A scene that commits later ends the retries.
        startup.scene_result(StartupScene::Ready, Duration::ZERO);
        assert!(startup.can_present());
        assert!(startup.scene_due.is_none());
    }

    #[test]
    fn a_surface_created_without_a_pending_scene_never_holds() {
        let startup = SurfaceStartup::start(false, true);
        assert!(startup.can_present());
        assert!(startup.hold_deadline().is_none());
        assert!(SurfaceStartup::default().hold_deadline().is_none());
    }

    #[test]
    fn explicit_scene_retry_resolves_startup_only_for_current_request() {
        use videorc_protocol::LayoutPreset::{ScreenCamera, ScreenOnly};

        let first = scene(ScreenOnly);
        let newer = scene(ScreenCamera);

        let mut startup = SurfaceStartup::start(true, true);
        startup.scene_result(StartupScene::Failed, SURFACE_RETRY_DELAY);
        assert!(startup.scene_due.is_some());

        // If the Studio changed the scene while CommitScene was in flight,
        // startup stays pending for the newer scene.
        assert!(!startup.complete_scene_if_current(&first, Some(&newer)));
        assert!(startup.scene_due.is_some());
        assert!(startup.ring_request().is_none());

        // When the explicit retry commits the still-current scene, startup
        // completes immediately and unblocks both native present and ring open.
        assert!(startup.complete_scene_if_current(&newer, Some(&newer)));
        assert!(startup.scene_due.is_none());
        assert!(!startup.session_owns_scene);
        assert!(matches!(
            startup.ring_request(),
            Some((RingRequest::Open, _))
        ));

        // Closed lease sockets disconnect instead of scheduling a timed retry;
        // live-socket RPC errors keep retrying.
        let closed_err = RpcError::not_connected("preview.cpu.open");
        assert!(
            classify_ring_rpc_failure(&closed_err, Some("lease socket closed".into())).as_deref()
                == Some("lease socket closed")
        );
        assert!(classify_ring_rpc_failure(&closed_err, None).is_some());
        let live_err = RpcError::new("preview.cpu.open", "internal", "temporary");
        assert_eq!(classify_ring_rpc_failure(&live_err, None), None);
    }

    /// #1639, as the renderer's reload effect: a session stops and the
    /// Studio's scene comes back, but the engine refuses the commit while the
    /// stopping session still holds its slot (`scene-reload-superseded`).
    /// The same scene is tried again (1 s, then 2 s, ...) and commits once the
    /// slot is free; it was dropped before, so the engine kept the session's
    /// scene until the Studio's next change.
    #[test]
    fn a_commit_refused_while_a_stop_finishes_is_tried_again_until_it_lands() {
        use videorc_protocol::LayoutPreset::{ScreenCamera, ScreenOnly};
        let mut policy = ScenePolicy::default();
        let only = scene(ScreenOnly);
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        policy.committed(only.clone());
        // A recording runs, then stops: the Studio's scene comes back.
        policy.changed(None);
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        // Refused: the stopping session is still in the engine's slot.
        let refused_at = tokio::time::Instant::now();
        assert_eq!(policy.superseded(), Duration::from_secs(1));
        let retry = policy.due.expect("the refused scene is due again");
        assert!(retry >= refused_at + Duration::from_secs(1));
        // Still refused: the wait doubles, and it is the same scene again.
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        assert_eq!(policy.superseded(), Duration::from_secs(2));
        // The slot is free: it commits, and nothing is left to send.
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        policy.committed(only.clone());
        assert_eq!(policy.due(Some(only.clone()), None), None);
        // A success starts the backoff over; a change during a wait wins.
        policy.changed(None);
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        assert_eq!(policy.superseded(), Duration::from_secs(1));
        let camera = scene(ScreenCamera);
        policy.changed(Some(&camera));
        assert_eq!(policy.due(Some(camera.clone()), None), Some(camera));
    }

    /// #1639: only the engine's "a session took the slot first" refusal is
    /// retried; any other failure stays a warning, as before.
    #[test]
    fn only_the_superseded_refusal_is_retried() {
        let refused = anyhow::Error::new(RpcError::new(
            "scene.load_from_capture_config",
            "scene-reload-superseded",
            "Idle capture-config scene reload was superseded by session startup",
        ))
        .context("scene.load_from_capture_config");
        assert!(scene_reload_was_superseded(&refused));
        let failed = anyhow::Error::new(RpcError::new(
            "scene.load_from_capture_config",
            "scene-commit-failed",
            "the compositor is gone",
        ))
        .context("scene.load_from_capture_config");
        assert!(!scene_reload_was_superseded(&failed));
        assert!(!scene_reload_was_superseded(&anyhow!(
            "the scene was not applied: idle"
        )));
    }

    /// Win11 VM grind: a commit naming a picture still being registered is
    /// tried again every 250 ms for 10 s; other refusals stay warnings.
    #[test]
    fn a_picture_still_being_registered_is_waited_for_ten_seconds() {
        let unregistered = anyhow::Error::new(RpcError::new(
            "scene.load_from_capture_config",
            "managed-background-rejected",
            "scene.load_from_capture_config failed: Managed background asset live-silk-satin is not registered.",
        ))
        .context("scene.load_from_capture_config");
        let mut policy = ScenePolicy::default();
        for _ in 0..40 {
            assert!(scene_waits_for_a_background(&unregistered, &policy));
            assert_eq!(policy.background_wait(), Duration::from_millis(250));
        }
        assert!(!scene_waits_for_a_background(&unregistered, &policy));
        // These waits leave the superseded backoff alone, and a commit that
        // lands starts the count again.
        assert_eq!(policy.superseded, 0);
        policy.committed(scene(videorc_protocol::LayoutPreset::ScreenOnly));
        assert!(scene_waits_for_a_background(&unregistered, &policy));

        let other = anyhow::Error::new(RpcError::new(
            "scene.load_from_capture_config",
            "managed-background-rejected",
            "Background path is outside the managed folder.",
        ));
        assert!(!scene_waits_for_a_background(
            &other,
            &ScenePolicy::default()
        ));
        assert!(!scene_reload_was_superseded(&unregistered));
    }

    /// S3.1b: the renderer's reload effect: a change commits once its wait
    /// runs out, the same scene twice commits once, and a hold (a session)
    /// makes the next allowed scene commit again even unchanged.
    #[test]
    fn the_studios_scene_is_committed_on_change_and_again_after_a_hold() {
        use videorc_protocol::LayoutPreset::{ScreenCamera, ScreenOnly};
        let mut policy = ScenePolicy::default();
        let only = scene(ScreenOnly);
        policy.changed(Some(&only));
        assert!(policy.due.is_some(), "the 250 ms wait runs");
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        policy.committed(only.clone());
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), None, "nothing new");
        // A session holds the scene, then ends: the scene comes back.
        policy.changed(None);
        assert_eq!(policy.due(None, None), None, "never while held");
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        policy.committed(only.clone());
        // A start that never ran still counts as a hold, as the effect does.
        policy.changed(None);
        policy.changed(Some(&only));
        assert_eq!(policy.due(Some(only.clone()), None), Some(only.clone()));
        policy.committed(only);
        let camera = scene(ScreenCamera);
        policy.changed(Some(&camera));
        assert_eq!(policy.due(Some(camera.clone()), None), Some(camera.clone()));
        // S3.1e: a scene the Studio's transaction committed is adopted, even
        // after a hold (a session's live switch), and never sent again.
        policy.changed(None);
        let only = scene(ScreenOnly);
        policy.changed(Some(&only));
        let commit = (1, only.clone());
        assert_eq!(policy.due(Some(only.clone()), Some(&commit)), None);
        assert_eq!(policy.committed.as_ref(), Some(&only));
        policy.changed(Some(&only));
        assert_eq!(
            policy.due(Some(only.clone()), Some(&commit)),
            None,
            "already the app's"
        );
        // Once only: a session's end commits the Studio's scene again.
        policy.changed(None);
        policy.changed(Some(&only));
        assert_eq!(
            policy.due(Some(only.clone()), Some(&commit)),
            Some(only.clone())
        );
        policy.committed(only.clone());
        assert_eq!(
            policy.due(Some(camera.clone()), Some(&(2, only.clone()))),
            Some(camera.clone())
        );
        // W128: a transaction put the camera on and an Off brings back the
        // scene this feed sent last: the backend shows the camera, so it goes.
        policy.committed(only.clone());
        policy.changed(Some(&only));
        assert_eq!(
            policy.due(Some(only.clone()), Some(&(3, camera.clone()))),
            Some(only.clone())
        );
        // The backend refuses it for now: every try sends it again, until it
        // lands.
        for _ in 0..2 {
            policy.superseded();
            assert_eq!(
                policy.due(Some(only.clone()), Some(&(3, camera.clone()))),
                Some(only.clone())
            );
        }
        policy.committed(only.clone());
        assert_eq!(policy.due(Some(only), Some(&(3, camera))), None);
    }

    /// S3.1b: a scene the backend commits on its own is the app's when it is
    /// newer or of another run, never while the feed's own commit is on its
    /// way (its echo can beat its answer).
    #[test]
    fn the_backends_own_scenes_become_the_apps() {
        let mut t = Telemetry::default();
        assert!(
            t.note_backend_scene(Some("run-1"), Some(10)),
            "the first scene"
        );
        assert_eq!(t.renderer_scene_revision, Some(10));
        assert!(
            !t.note_backend_scene(Some("run-1"), Some(9)),
            "an older one"
        );
        assert!(
            !t.note_backend_scene(Some("run-1"), Some(10)),
            "the same one"
        );
        assert!(t.note_backend_scene(Some("run-1"), Some(12)), "a newer one");
        assert!(t.note_backend_scene(Some("run-2"), Some(3)), "another run");
        assert_eq!(t.renderer_scene_revision, Some(3));
        t.scene_commit_in_flight = true;
        assert!(
            !t.note_backend_scene(Some("run-2"), Some(40)),
            "own commit in flight"
        );
        assert!(!t.note_backend_scene(Some("run-2"), None));
        t.scene_commit_in_flight = false;
        assert!(t.note_backend_scene(Some("run-2"), Some(40)));
        assert_eq!(t.scene_adoptions, 4);
    }

    #[test]
    fn a_measurement_counts_only_its_window() {
        let mut t = Telemetry::default();
        let t0 = Instant::now();
        t.note_commit(t0);
        t.presented = 1;
        t.start_measurement();
        for i in 1..=5u64 {
            let at = t0 + Duration::from_millis(i * 20);
            t.note_commit(at);
            t.note_latency(at, 3.0);
            t.presented += 1;
        }
        t.frames_rendered = 9;
        t.presented_frame_id = 8;
        let report = t.finish_measurement();
        assert_eq!(report.presented, 5);
        assert_eq!(report.interval.n, 4);
        assert!((report.measured_fps.unwrap() - 50.0).abs() < 0.01);
        assert_eq!(report.input_to_present.p50, Some(3.0));
        assert_eq!(report.compositor_frame_lag, 1);
        assert!(
            t.finish_measurement() == MeasureReport::default(),
            "one window at a time"
        );
        // The present report carries the latencies now.
        assert_eq!(t.present_params().input_to_present_latency_p95_ms, Some(3));
    }

    #[test]
    fn the_surface_says_what_the_scene_shows() {
        use videorc_protocol::LayoutPreset::{ScreenCamera, ScreenOnly};
        let fallback = PreviewSurfaceSource::Synthetic;
        assert_eq!(
            surface_source(None, &fallback),
            PreviewSurfaceSource::Synthetic
        );
        assert_eq!(
            surface_source(Some(&scene(ScreenOnly)), &fallback),
            PreviewSurfaceSource::Synthetic
        );
        let mut screen = scene(ScreenCamera);
        screen.sources.test_pattern = false;
        screen.sources.screen_id = Some("screen:1".into());
        assert_eq!(
            surface_source(Some(&screen), &fallback),
            PreviewSurfaceSource::Screen
        );
        screen.sources.screen_id = None;
        screen.sources.camera_id = Some("cam".into());
        assert_eq!(
            surface_source(Some(&screen), &fallback),
            PreviewSurfaceSource::Camera
        );
    }

    #[test]
    fn the_default_bounds_are_a_visible_720p_slot() {
        let bounds = default_bounds();
        assert_eq!(crate::bounds::render_size(&bounds), (1280, 720));
        assert_eq!(bounds.visible, Some(true));
    }
}

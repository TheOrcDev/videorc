//! Blind spots (plan 283): where the camera covers the screen in the
//! viewers' picture, as places on the real desktop, so the app can outline
//! them there.
//!
//! This is Point's mapping ([`super::point_canvas_mapping`]) run backwards,
//! through the same [`super::BasePlacement`], for the scene a tick really
//! draws: after scene motion, Focus zoom and the hold for a new capture's
//! first frame. Three steps, all pure:
//!
//! 1. the camera's box on the canvas, through the fit its own draw uses;
//! 2. that box back through the screen's stage, fit, crop and zoom, to a part
//!    of the captured picture;
//! 3. that part to the desktop, through the display's (or window's) place.
//!
//! The backend sends finished desktop rectangles: it already looks displays
//! and windows up for Focus zoom, so the app only draws. Off, a tick reads one
//! atomic and does nothing else. On, a client hears only changes, at most
//! every [`MOVING_EVERY`] while Focus zoom moves the picture.
//!
//! The outline can stay on for hours with nothing recording, and then no
//! compositor may run: the Preview rests while its page is away. The screen
//! capture still runs, so [`follow_at_rest`] looks every [`REST_EVERY`]
//! instead, at the same scene and frames, and draws nothing.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{
    BasePlacement, CompositorRenderCache, CompositorSceneSnapshot, SceneTransition,
    base_source_placement, pack_render_dimensions, picture_drawn, scene_accepts_source,
    scene_blit_options, scene_transition_progress, source_fit, unpack_render_dimensions,
};
use crate::focus_zoom_pointer::{PointerRect, content_place};
use crate::frame_store::ContentPlace;
use crate::protocol::{
    BlindSpot, BlindSpotRect, BlindSpotShape, BlindSpotsStatus, SceneSource, SceneSourceKind,
};
use crate::scene_geometry::{
    SceneMask, SignedPixelRect, scene_crop_from_transform, scene_source_rect_pixels,
    scene_source_render_transform,
};
use crate::state::AppState;

/// The event every change goes out as.
pub(crate) const CHANGED_EVENT: &str = "blindSpots.changed";
/// While Focus zoom moves the picture, a client hears it at most this often.
/// The last place always goes out: a skipped change is still a change on the
/// next tick.
const MOVING_EVERY: Duration = Duration::from_millis(50);
/// How often places are looked up while no compositor runs: as often as a
/// moved window is looked up anyway (`WINDOW_BOUNDS_REFRESH`).
const REST_EVERY: Duration = Duration::from_millis(250);
/// How long a session that grabs the screen itself waits for the app to say
/// the outline is dark, before it gives up and does not start.
const CLEAR_WAIT: Duration = Duration::from_secs(2);
/// After that word: a few frames for the window server to draw the change.
const CLEAR_SETTLE: Duration = Duration::from_millis(100);
/// Why such a session did not start.
const NOT_CLEARED: &str = "Blind spots is still on your screen, and viewers would see it at this quality. Turn off Blind spots, then record or go live again.";
/// Two places closer than this, in desktop units, are the same place.
const SAME_PLACE: f64 = 0.25;
/// A covered part thinner than this, in desktop units, is no blind spot: it
/// is the rounding of a box that only touches the screen's edge.
const THINNEST: f64 = 2.0;

/// Edges rather than origin and size: every step cuts or maps them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Edges {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Edges {
    fn of(rect: SignedPixelRect) -> Self {
        Self {
            left: rect.x as f64,
            top: rect.y as f64,
            right: rect.right() as f64,
            bottom: rect.bottom() as f64,
        }
    }

    fn cut(self, other: Self) -> Option<Self> {
        let cut = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (cut.right > cut.left && cut.bottom > cut.top).then_some(cut)
    }

    /// Both axes through `map`, in order whichever way it runs.
    fn through(self, map: impl Fn(f64, f64) -> (f64, f64)) -> Self {
        let (x0, y0) = map(self.left, self.top);
        let (x1, y1) = map(self.right, self.bottom);
        Self {
            left: x0.min(x1),
            top: y0.min(y1),
            right: x0.max(x1),
            bottom: y0.max(y1),
        }
    }

    fn width(self) -> f64 {
        self.right - self.left
    }

    fn height(self) -> f64 {
        self.bottom - self.top
    }

    fn wire(self) -> BlindSpotRect {
        BlindSpotRect {
            x: self.left,
            y: self.top,
            width: self.width(),
            height: self.height(),
        }
    }
}

/// The scene one tick draws on one canvas.
#[derive(Clone, Copy)]
struct DrawnScene<'a> {
    snapshot: &'a CompositorSceneSnapshot,
    canvas: (u32, u32),
    /// The captured picture this leg draws; `None` draws no screen.
    screen: Option<(u32, u32)>,
    /// Where its capture said a window sits in that picture.
    content: Option<ContentPlace>,
    /// The camera's frame, for a camera shown whole (Fit).
    camera: Option<(u32, u32)>,
    background_drawn: bool,
}

/// A camera box on the canvas: whole (its shape's own box) and the part of it
/// that is on air.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CameraBox {
    whole: Edges,
    drawn: Edges,
    mask: SceneMask,
}

/// `source`'s box as its draw lays it out: the stage, Fit or Fill, the canvas
/// edge, and the sides Hide edges trims off a green screen.
fn camera_box(scene: &DrawnScene<'_>, source: &SceneSource) -> Option<CameraBox> {
    let (width, height) = scene.canvas;
    let stage = super::drawn_stage(scene.snapshot, scene.background_drawn)?;
    let transform = scene_source_render_transform(&source.transform, &source.kind, stage);
    let rect = scene_source_rect_pixels(&transform, width, height)?;
    let options = scene_blit_options(
        &source.kind,
        &scene.snapshot.layout,
        scene_crop_from_transform(&transform),
    );
    let canvas = Edges {
        left: 0.0,
        top: 0.0,
        right: f64::from(width),
        bottom: f64::from(height),
    };
    let Some((camera_width, camera_height)) = scene.camera.filter(|(w, h)| *w > 0 && *h > 0) else {
        // No frame: the compositor fills the whole box ("unavailable").
        let whole = Edges::of(rect);
        return Some(CameraBox {
            whole,
            drawn: whole.cut(canvas)?,
            mask: options.mask,
        });
    };
    let fit = source_fit(
        camera_width,
        camera_height,
        rect,
        options.contain,
        options.crop,
        options.pan,
    )?;
    let whole = Edges::of(fit.rect());
    let mut drawn = whole.cut(canvas)?;
    if let Some(key) = options.chroma_key.filter(|key| !key.edges.is_none()) {
        let placement = BasePlacement {
            fit,
            source_width: camera_width,
            source_height: camera_height,
            mirror_x: options.mirror_x,
        };
        let [u_min, v_min, u_max, v_max] = key.edges.kept_uv();
        let kept = Edges {
            left: u_min * f64::from(camera_width),
            top: v_min * f64::from(camera_height),
            right: u_max * f64::from(camera_width),
            bottom: v_max * f64::from(camera_height),
        };
        drawn = drawn.cut(kept.through(|x, y| placement.to_canvas(x, y)))?;
    }
    Some(CameraBox {
        whole,
        drawn,
        mask: options.mask,
    })
}

/// The scene's screen or window, when it has one a viewer sees. A test
/// pattern has no place on a desktop.
fn base_source(snapshot: &CompositorSceneSnapshot) -> Option<(usize, &SceneSource)> {
    let scene = snapshot.scene.as_ref()?;
    let index = crate::focus_zoom::base_source_index(scene)?;
    let source = &scene.sources[index];
    (matches!(
        source.kind,
        SceneSourceKind::Screen | SceneSourceKind::Window
    ) && source.device_id.is_some())
    .then_some((index, source))
}

/// Every camera that covers part of the scene's screen, on the desktop.
/// `place` is where the captured display or window is.
fn blind_spots(scene: &DrawnScene<'_>, place: PointerRect) -> Vec<BlindSpot> {
    let Some(frame) = scene.screen.filter(|(w, h)| *w > 0 && *h > 0) else {
        return Vec::new();
    };
    let Some((base, base_source)) = base_source(scene.snapshot) else {
        return Vec::new();
    };
    let Some(placement) = base_source_placement(
        scene.snapshot,
        scene.canvas,
        Some(frame),
        scene.background_drawn,
    ) else {
        return Vec::new();
    };
    if !(place.width > 0.0 && place.height > 0.0) {
        return Vec::new();
    }
    // A resized window doesn't fill its picture: the empty part beside it is
    // no window to cover, and a window nobody placed has no blind spots.
    let is_window = base_source.kind == SceneSourceKind::Window;
    let Some(content) = content_place(is_window, scene.content) else {
        return Vec::new();
    };
    let to_desktop = |x: f64, y: f64| {
        let (x, y) = placement.to_source(x, y);
        (
            place.x + (x - content.x) / content.width * place.width,
            place.y + (y - content.y) / content.height * place.height,
        )
    };
    let place = Edges {
        left: place.x,
        top: place.y,
        right: place.x + place.width,
        bottom: place.y + place.height,
    };
    let shown = Edges::of(placement.fit.rect());
    let sources = scene
        .snapshot
        .scene
        .as_ref()
        .map(|scene| scene.sources.as_slice())
        .unwrap_or_default();
    // Drawn in order: only what comes after the screen lies over it.
    sources[base + 1..]
        .iter()
        .filter(|source| {
            source.visible && source.kind == SceneSourceKind::Camera && source.device_id.is_some()
        })
        .filter_map(|source| {
            let camera = camera_box(scene, source)?;
            let covered = camera
                .drawn
                .cut(shown)?
                .through(to_desktop)
                .cut(place)
                .filter(|cut| cut.width() >= THINNEST && cut.height() >= THINNEST)?;
            let whole = camera.whole.through(to_desktop);
            let short_side = whole.width().min(whole.height());
            Some(BlindSpot {
                frame: whole.wire(),
                covered: covered.wire(),
                shape: match camera.mask {
                    SceneMask::None => BlindSpotShape::Rectangle,
                    SceneMask::Circle => BlindSpotShape::Circle,
                    SceneMask::Rounded { radius_pct } => BlindSpotShape::Rounded {
                        radius: short_side * f64::from(radius_pct.min(50)) / 100.0,
                    },
                },
            })
        })
        .collect()
}

/// The switch, and what clients last heard. One per backend.
#[derive(Debug, Default)]
pub struct BlindSpotsControl {
    enabled: AtomicBool,
    /// Counts the switch's changes: a [`follow_at_rest`] ends with its own.
    switched: AtomicU64,
    /// The program's canvas, packed; 0 while unknown.
    canvas: AtomicU64,
    /// How many [`SessionDraws`] are held.
    sessions: AtomicUsize,
    told: Mutex<Told>,
}

#[derive(Debug, Default)]
struct Told {
    /// `None` until a tick has answered since the switch went on.
    status: Option<BlindSpotsStatus>,
    at: Option<Instant>,
    grab: Grab,
    /// Counts what the ticks said: [`follow_at_rest`] never speaks after one
    /// with something it read before.
    ticks: u64,
}

/// The [`DisplayGrab`]s, under the lock everything is said under: nothing
/// said after a hold began can name a spot.
#[derive(Debug, Default)]
struct Grab {
    held: usize,
    /// The number of the hold that runs, or of the last one.
    number: u32,
    /// The last hold the app answered.
    cleared: u32,
}

impl Grab {
    fn hold(&self) -> Option<u32> {
        (self.held > 0).then_some(self.number)
    }
}

impl BlindSpotsControl {
    /// The one read a tick does while Blind spots is off.
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// On or off. Turning on forgets the last answer, so the next tick gives
    /// a fresh one even when it is empty; on while on changes nothing. With
    /// it, only for the call that turned it on: that switch-on's number.
    pub fn set(&self, enabled: bool) -> (BlindSpotsStatus, Option<u64>) {
        let mut told = self.lock();
        let mut turned_on = None;
        if self.enabled.swap(enabled, Ordering::Relaxed) != enabled {
            let number = self.switched.fetch_add(1, Ordering::SeqCst) + 1;
            turned_on = enabled.then_some(number);
            told.status = None;
            told.at = None;
        }
        let status = told.status.clone().unwrap_or(BlindSpotsStatus {
            enabled,
            hold: told.grab.hold(),
            ..BlindSpotsStatus::default()
        });
        (status, turned_on)
    }

    /// The canvas the program is drawn on, as the app's scene says it or a
    /// tick draws it: the shape [`follow_at_rest`] lays the scene out on.
    pub(crate) fn canvas_is(&self, (width, height): (u32, u32)) {
        if width > 0 && height > 0 {
            self.canvas
                .store(pack_render_dimensions(width, height), Ordering::Relaxed);
        }
    }

    fn canvas(&self) -> Option<(u32, u32)> {
        match self.canvas.load(Ordering::Relaxed) {
            0 => None,
            packed => Some(unpack_render_dimensions(packed)),
        }
    }

    /// Says nothing is covered, for as long as the answer is held. The hold to
    /// wait for, or none while Blind spots is off: read under the lock that
    /// [`Self::set`] switches under, so whoever turns it on after this hears of
    /// the hold first.
    fn grab(self: &Arc<Self>) -> (DisplayGrab, Option<u32>) {
        let mut told = self.lock();
        if told.grab.held == 0 {
            told.grab.number = told.grab.number.wrapping_add(1).max(1);
        }
        told.grab.held += 1;
        let wait_for = self.enabled().then_some(told.grab.number);
        (DisplayGrab(Arc::clone(self)), wait_for)
    }

    /// The app's answer to a hold: its outline is dark.
    pub(crate) fn cleared(&self, hold: u32) {
        self.lock().grab.cleared = hold;
    }

    /// Whether `hold` can go ahead: the app answered it, or was told to stop
    /// (its window is gone before it says so).
    fn is_clear(&self, hold: u32) -> bool {
        !self.enabled() || self.lock().grab.cleared == hold
    }

    /// The Windows media session draws the program itself from here on.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn session_draws(self: &Arc<Self>) -> SessionDraws {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        SessionDraws(Arc::clone(self))
    }

    /// Whether the compositor's own tick is the one that says where: Blind
    /// spots is on, and no session draws the program instead. Both ticking,
    /// as while one takes over, would answer for two pictures in turn.
    pub(super) fn compositor_speaks(&self) -> bool {
        self.enabled() && self.sessions.load(Ordering::SeqCst) == 0
    }

    /// Hands `tell` the status when clients should hear it now. It tells under
    /// the lock, so clients hear things in the order they were decided: a tick
    /// that began before a hold can't speak after it.
    fn say(&self, status: BlindSpotsStatus, now: Instant, tell: impl FnOnce(BlindSpotsStatus)) {
        let mut told = self.lock();
        told.ticks = told.ticks.wrapping_add(1);
        if let Some(status) = self.next(&mut told, status, now) {
            tell(status);
        }
    }

    /// The same for what was read while no tick ran, unless one has spoken
    /// `since`: it knows better.
    fn say_at_rest(
        &self,
        since: u64,
        status: BlindSpotsStatus,
        now: Instant,
        tell: impl FnOnce(BlindSpotsStatus),
    ) {
        let mut told = self.lock();
        if told.ticks == since
            && let Some(status) = self.next(&mut told, status, now)
        {
            tell(status);
        }
    }

    fn ticks(&self) -> u64 {
        self.lock().ticks
    }

    /// `status` when clients should hear it now.
    fn next(
        &self,
        told: &mut Told,
        mut status: BlindSpotsStatus,
        now: Instant,
    ) -> Option<BlindSpotsStatus> {
        // Turned off since this tick began.
        if !self.enabled() {
            return None;
        }
        if let Some(hold) = told.grab.hold() {
            status = BlindSpotsStatus {
                enabled: true,
                hold: Some(hold),
                ..BlindSpotsStatus::default()
            };
        }
        if let Some(last) = told.status.as_ref() {
            if same_status(last, &status) {
                return None;
            }
            // Only a moving picture waits: the first spot, the last one going
            // and another screen are said at once.
            let moving = !last.spots.is_empty()
                && !status.spots.is_empty()
                && last.source_id == status.source_id;
            if moving
                && told
                    .at
                    .is_some_and(|at| now.saturating_duration_since(at) < MOVING_EVERY)
            {
                return None;
            }
        }
        told.status = Some(status.clone());
        told.at = Some(now);
        Some(status)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Told> {
        self.told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A session whose screen FFmpeg grabs from macOS itself (the fallback without
/// the encoder bridge). That capture has no exclusion list, so it would show
/// the outline to viewers, whatever the Preview's own capture leaves out:
/// while one of these is held, there are no spots.
#[derive(Debug)]
pub struct DisplayGrab(Arc<BlindSpotsControl>);

impl Drop for DisplayGrab {
    fn drop(&mut self) {
        let mut told = self.0.lock();
        told.grab.held -= 1;
        if told.grab.held == 0 {
            // "Dark for a session" is over: the next look answers afresh.
            told.status = None;
            told.at = None;
        }
    }
}

/// Held while the Windows D3D11 session's loop draws the program.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug)]
pub(crate) struct SessionDraws(Arc<BlindSpotsControl>);

#[cfg(any(target_os = "windows", test))]
impl Drop for SessionDraws {
    fn drop(&mut self) {
        self.0.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Taken before such a session's FFmpeg starts. The outline may be on the
/// screen at that moment (it stays until the streamer turns it off), so this
/// waits until the app has made it dark, and fails when it doesn't.
/// Windows keeps the outline out of GDI's grab too, and needs none.
pub(crate) async fn hold_for_display_grab(state: &AppState) -> anyhow::Result<DisplayGrab> {
    let control = &state.blind_spots;
    let (grab, wait_for) = control.grab();
    control.say(BlindSpotsStatus::default(), Instant::now(), |status| {
        state.emit_event(CHANGED_EVENT, status);
    });
    let Some(hold) = wait_for else {
        return Ok(grab);
    };
    let deadline = tokio::time::Instant::now() + CLEAR_WAIT;
    while !control.is_clear(hold) {
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!(NOT_CLEARED);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(CLEAR_SETTLE).await;
    Ok(grab)
}

fn same_rect(a: BlindSpotRect, b: BlindSpotRect) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < SAME_PLACE;
    near(a.x, b.x)
        && near(a.y, b.y)
        && near(a.x + a.width, b.x + b.width)
        && near(a.y + a.height, b.y + b.height)
}

fn same_shape(a: BlindSpotShape, b: BlindSpotShape) -> bool {
    match (a, b) {
        (BlindSpotShape::Rounded { radius: a }, BlindSpotShape::Rounded { radius: b }) => {
            (a - b).abs() < SAME_PLACE
        }
        _ => a == b,
    }
}

fn same_status(a: &BlindSpotsStatus, b: &BlindSpotsStatus) -> bool {
    a.enabled == b.enabled
        && a.hold == b.hold
        && a.source_id == b.source_id
        && a.spots.len() == b.spots.len()
        && a.spots.iter().zip(&b.spots).all(|(a, b)| {
            same_rect(a.frame, b.frame)
                && same_rect(a.covered, b.covered)
                && same_shape(a.shape, b.shape)
        })
}

/// The camera frame a tick draws. One too old isn't drawn: its whole box is
/// filled in instead, so it has no picture to fit.
pub(super) fn drawn_camera_size<P>(
    frame: Option<&crate::frame_store::FrameHandle<P>>,
) -> Option<(u32, u32)> {
    frame
        .filter(|frame| !super::source_frame_is_too_stale(frame.captured_at))
        .map(|frame| (frame.width, frame.height))
}

/// What one tick draws on the program leg.
pub(super) struct Tick<'a> {
    pub snapshot: Option<&'a CompositorSceneSnapshot>,
    pub canvas: (u32, u32),
    pub screen: Option<(u32, u32)>,
    pub content: Option<ContentPlace>,
    pub camera: Option<(u32, u32)>,
    pub background_drawn: bool,
    /// The viewers' picture isn't the scene at rest: a takeover covers it, a
    /// performance check draws its own, or a glide is between two scenes.
    pub paused: bool,
}

/// Whether a scene motion is still under way at `now`.
pub(super) fn gliding(transition: Option<&SceneTransition>, now: Instant) -> bool {
    transition.is_some_and(|transition| scene_transition_progress(transition, now) < 1.0)
}

/// One tick while Blind spots is on: tell clients when what the camera covers
/// has changed.
pub(super) fn publish_for_tick(state: &AppState, tick: Tick<'_>) {
    state.blind_spots.canvas_is(tick.canvas);
    let status = status_now(state, &tick);
    state.blind_spots.say(status, Instant::now(), |status| {
        state.emit_event(CHANGED_EVENT, status);
    });
}

fn status_now(state: &AppState, tick: &Tick<'_>) -> BlindSpotsStatus {
    let paused = tick.paused || state.screen_privacy.view().hidden;
    status_for_tick(tick, paused, |source| {
        crate::focus_zoom_pointer::source_place(&source.kind, source.device_id.as_deref()?)
    })
}

/// What a tick would draw now, read while none runs.
struct Resting {
    snapshot: Option<CompositorSceneSnapshot>,
    canvas: (u32, u32),
    screen: Option<(u32, u32)>,
    content: Option<ContentPlace>,
    camera: Option<(u32, u32)>,
    background_drawn: bool,
    paused: bool,
}

impl Resting {
    fn tick(&self) -> Tick<'_> {
        Tick {
            snapshot: self.snapshot.as_ref(),
            canvas: self.canvas,
            screen: self.screen,
            content: self.content,
            camera: self.camera,
            background_drawn: self.background_drawn,
            paused: self.paused,
        }
    }
}

/// `None` while a compositor or a session speaks for itself, while the canvas
/// is unknown, or while a source is being changed: the next look finds it.
async fn resting(state: &AppState) -> Option<Resting> {
    if !state.blind_spots.compositor_speaks() {
        return None;
    }
    let canvas = state.blind_spots.canvas()?;
    let cache = {
        let compositor = state.compositor.lock().await;
        if compositor.run_id.is_some() {
            return None;
        }
        CompositorRenderCache::from_runtime(&compositor)
    };
    let snapshot = cache.snapshot.as_ref();
    let screen = crate::preview_screen::try_preview_screen_frame_source(state)
        .ok()?
        .filter(|source| scene_accepts_source(snapshot, source.source_key()));
    let screen = match screen {
        Some(source) => source.try_latest_confirmed_frame().ok()?,
        None => None,
    };
    let camera = crate::preview_camera::try_preview_camera_frame_source(state)
        .ok()?
        .filter(|source| scene_accepts_source(snapshot, source.source_key()));
    let camera = match camera {
        Some(source) => source.try_latest_frame_result().ok()?,
        None => None,
    };
    Some(Resting {
        canvas,
        screen: screen
            .as_ref()
            .map(|(frame, _)| (frame.width, frame.height)),
        content: screen.as_ref().and_then(|(frame, _)| frame.content()),
        camera: drawn_camera_size(camera.as_ref().map(|(frame, _)| frame)),
        background_drawn: picture_drawn(cache.background_image_source.as_ref()),
        paused: cache.benchmark
            || cache.active_image_source.is_some()
            || gliding(cache.transition.as_ref(), Instant::now()),
        snapshot: cache.snapshot,
    })
}

/// Follows the camera, the window and the display while no compositor runs,
/// for as long as Blind spots stays on since `switched`.
async fn follow_at_rest(state: AppState, switched: u64) {
    while state.blind_spots.switched.load(Ordering::SeqCst) == switched {
        let since = state.blind_spots.ticks();
        if let Some(resting) = resting(&state).await {
            let status = status_now(&state, &resting.tick());
            state
                .blind_spots
                .say_at_rest(since, status, Instant::now(), |status| {
                    state.emit_event(CHANGED_EVENT, status);
                });
        }
        tokio::time::sleep(REST_EVERY).await;
    }
}

fn status_for_tick(
    tick: &Tick<'_>,
    paused: bool,
    place: impl FnOnce(&SceneSource) -> Option<PointerRect>,
) -> BlindSpotsStatus {
    let on = BlindSpotsStatus {
        enabled: true,
        ..BlindSpotsStatus::default()
    };
    let Some(snapshot) = tick.snapshot.filter(|_| !paused) else {
        return on;
    };
    let Some((_, source)) = base_source(snapshot) else {
        return on;
    };
    let drawn = DrawnScene {
        snapshot,
        canvas: tick.canvas,
        screen: tick.screen,
        content: tick.content,
        camera: tick.camera,
        background_drawn: tick.background_drawn,
    };
    BlindSpotsStatus {
        source_id: source.device_id.clone(),
        spots: place(source)
            .map(|place| blind_spots(&drawn, place))
            .unwrap_or_default(),
        ..on
    }
}

/// The Windows D3D11 session's tick, which draws `edit` instead of the
/// compositor's own scene.
#[cfg(target_os = "windows")]
pub(crate) fn publish_for_windows_tick(
    state: &AppState,
    edit: &super::CompositorSourceEdit,
    canvas: (u32, u32),
    screen: Option<(u32, u32)>,
    camera: Option<(u32, u32)>,
    background_drawn: bool,
    paused: bool,
) {
    publish_for_tick(
        state,
        Tick {
            snapshot: Some(&edit.primary),
            canvas,
            screen,
            // Windows captures whole displays only, which fill their picture.
            content: None,
            camera,
            background_drawn,
            paused,
        },
    );
}

impl super::CompositorRuntime {
    /// For the Windows session's tick: a performance check or a glide.
    #[cfg(target_os = "windows")]
    pub(crate) fn blind_spots_paused(&self, now: Instant) -> bool {
        self.benchmark_scene.is_some() || gliding(self.scene_transition.as_ref(), now)
    }
}

/// `blindSpots.set`.
pub(crate) fn set(state: &AppState, enabled: bool) -> BlindSpotsStatus {
    let (status, turned_on) = state.blind_spots.set(enabled);
    if let Some(switched) = turned_on {
        tokio::spawn(follow_at_rest(state.clone(), switched));
    }
    status
}

#[cfg(test)]
#[path = "compositor_blind_spots_tests.rs"]
mod tests;

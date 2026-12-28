//! Focus zoom (plan 269 S1): one key eases the scene's screen or window into
//! a zoom around the pointer and back out.
//!
//! The zoom is a crop of the base capture source (the scene's screen, window
//! or test pattern; never the camera), applied once per tick at the
//! compositor's snapshot choke point after scene motion, so the Preview, the
//! recording, every stream leg and Clips draw the same picture by
//! construction. The capture itself never changes: pressing the key never
//! re-opens a capture. The separate Screen file is derived before the zoom and
//! stays the whole screen (plan 269 D10).
//!
//! Everything here is pure except [`FocusZoomControl`], the one mutex the RPC
//! writes the request into and the render loop advances the animation under.

use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use crate::protocol::{
    FocusZoomFollow, FocusZoomStatus, Scene, SceneSourceKind, SceneTransform, SourceSelection,
};

/// Plan 269 D4: the default zoom.
pub const DEFAULT_LEVEL: f64 = 2.0;
pub const MIN_LEVEL: f64 = 1.25;
pub const MAX_LEVEL: f64 = 4.0;
/// How long the zoom takes to ease in or out.
pub const EASE: Duration = Duration::from_millis(450);
/// The event every change of the request goes out as, including the
/// backend's own (Hide screen, a scene without a screen).
pub const CHANGED_EVENT: &str = "focusZoom.changed";

/// Shown while the scene has nothing to zoom into.
pub const NO_SCREEN_REASON: &str = "Focus zoom needs a screen or window in the scene.";
/// Shown while the screen is hidden.
pub const HIDDEN_REASON: &str = "Focus zoom is off while the screen is hidden.";
/// Shown while a performance check composes its own scene.
pub const BENCHMARK_REASON: &str = "Focus zoom is off during a performance check.";
/// Shown where the backend cannot read the pointer.
pub const PLATFORM_REASON: &str = "Focus zoom isn't available on this computer yet.";
/// Shown on a Linux Wayland session, which shares no pointer (plan 269 S6).
pub const WAYLAND_REASON: &str =
    "Focus zoom follows the pointer, and Wayland doesn't share where it is.";
/// Shown for a window shared through the Linux desktop portal, which says
/// nothing of where the window is (plan 269 S6, Neon review #3286).
pub const SHARED_WINDOW_REASON: &str =
    "Focus zoom can't find the pointer over a shared window here. Share the screen to zoom.";

/// Why the pointer can't be read for the scene.
pub fn platform_reason(platform: crate::focus_zoom_pointer::PointerPlatform) -> &'static str {
    match platform {
        crate::focus_zoom_pointer::PointerPlatform::Wayland => WAYLAND_REASON,
        crate::focus_zoom_pointer::PointerPlatform::SharedWindow => SHARED_WINDOW_REASON,
        _ => PLATFORM_REASON,
    }
}

/// A point in the base source's own picture: 0 to 1 across its full width
/// and height, before any crop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourcePoint {
    pub x: f64,
    pub y: f64,
}

impl SourcePoint {
    pub const CENTRE: SourcePoint = SourcePoint { x: 0.5, y: 0.5 };
}

/// The part of the source the user's own crop keeps, in source fractions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleArea {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl VisibleArea {
    pub fn of(transform: &SceneTransform) -> Self {
        let left = transform.crop_left.clamp(0.0, 0.95);
        let top = transform.crop_top.clamp(0.0, 0.95);
        let right = transform.crop_right.clamp(0.0, 0.95);
        let bottom = transform.crop_bottom.clamp(0.0, 0.95);
        Self {
            left,
            top,
            width: (1.0 - left - right).max(0.01),
            height: (1.0 - top - bottom).max(0.01),
        }
    }
}

/// The middle part of the view, as a fraction of its size, where the
/// pointer can move without panning the view.
pub fn still_zone(follow: FocusZoomFollow) -> f64 {
    match follow {
        FocusZoomFollow::Calm => 0.6,
        FocusZoomFollow::Tight => 0.2,
    }
}

/// How quickly the view catches up with the pointer once it leaves the
/// still zone: the time constant of an exponential follow.
pub fn time_constant(follow: FocusZoomFollow) -> Duration {
    match follow {
        FocusZoomFollow::Calm => Duration::from_millis(220),
        FocusZoomFollow::Tight => Duration::from_millis(90),
    }
}

/// Clamp a requested level to what the zoom supports; a level that is not a
/// number is the default.
pub fn clamp_level(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(MIN_LEVEL, MAX_LEVEL)
    } else {
        DEFAULT_LEVEL
    }
}

/// The crop that shows `level`× of `transform`'s visible area around
/// `centre`, kept inside the visible area. The visible area's aspect is kept,
/// so the box draws the zoom without stretching it in Fill and Fit alike.
pub fn zoomed_transform(
    transform: &SceneTransform,
    centre: SourcePoint,
    level: f64,
) -> SceneTransform {
    if level.is_nan() || level <= 1.0 {
        return transform.clone();
    }
    let area = VisibleArea::of(transform);
    let width = area.width / level;
    let height = area.height / level;
    let left = clamp_span_start(centre.x - width / 2.0, area.left, area.width, width);
    let top = clamp_span_start(centre.y - height / 2.0, area.top, area.height, height);
    SceneTransform {
        crop_left: left,
        crop_top: top,
        crop_right: (1.0 - left - width).max(0.0),
        crop_bottom: (1.0 - top - height).max(0.0),
        ..transform.clone()
    }
}

fn clamp_span_start(start: f64, area_start: f64, area_span: f64, span: f64) -> f64 {
    let max = area_start + area_span - span;
    if !start.is_finite() {
        return area_start + (area_span - span) / 2.0;
    }
    start.clamp(area_start, max.max(area_start))
}

/// The index of the scene's base capture source: the first visible screen,
/// window or test pattern. The camera is never zoomed (plan 269 D2).
pub fn base_source_index(scene: &Scene) -> Option<usize> {
    scene.sources.iter().position(|source| {
        source.visible
            && matches!(
                source.kind,
                SceneSourceKind::Screen | SceneSourceKind::Window | SceneSourceKind::TestPattern
            )
    })
}

/// Apply one tick's zoom to a scene: the base source's crop becomes the
/// zoomed crop. A scene without a base source is unchanged.
pub fn apply_to_scene(scene: &mut Scene, frame: FocusZoomFrame) {
    if let Some(index) = base_source_index(scene) {
        let source = &mut scene.sources[index];
        source.transform = zoomed_transform(&source.transform, frame.centre, frame.level);
    }
}

/// `ease_in_out_cubic`, the scene motion's curve: soft start, soft landing,
/// no overshoot.
fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Move `current` toward keeping `pointer` inside the still zone of a view
/// `view` wide, over `dt`. Frame-rate independent: two half steps land where
/// one whole step does.
pub fn follow_axis(
    current: f64,
    pointer: f64,
    view: f64,
    follow: FocusZoomFollow,
    dt: Duration,
) -> f64 {
    let half_zone = view * still_zone(follow) / 2.0;
    let target = if pointer > current + half_zone {
        pointer - half_zone
    } else if pointer < current - half_zone {
        pointer + half_zone
    } else {
        return current;
    };
    let tau = time_constant(follow).as_secs_f64();
    let alpha = 1.0 - (-dt.as_secs_f64() / tau).exp();
    current + (target - current) * alpha
}

/// What the user asked for, through the key, the Studio's control or ⌘K.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusZoomRequest {
    pub on: bool,
    pub level: f64,
    pub follow: FocusZoomFollow,
    /// Reduce Motion: cut in and out, and follow without easing.
    pub instant: bool,
}

impl Default for FocusZoomRequest {
    fn default() -> Self {
        Self {
            on: false,
            level: DEFAULT_LEVEL,
            follow: FocusZoomFollow::default(),
            instant: false,
        }
    }
}

/// One tick's zoom: how far in, and around which point of the source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusZoomFrame {
    pub level: f64,
    pub centre: SourcePoint,
}

/// The eased level and the followed centre between ticks.
#[derive(Debug, Clone, Default)]
pub struct FocusZoomAnimator {
    from: f64,
    to: f64,
    started_at: Option<Instant>,
    centre: Option<SourcePoint>,
    pointer: Option<SourcePoint>,
    last_tick: Option<Instant>,
    /// Point's Zoom look holds a spot: the view centres on it rather than
    /// only keeping it inside the still zone (plan 274 S3).
    centring: bool,
}

impl FocusZoomAnimator {
    fn level_at(&self, now: Instant) -> f64 {
        let to = if self.to > 0.0 { self.to } else { 1.0 };
        match self.started_at {
            None => to,
            Some(started_at) => {
                let from = if self.from > 0.0 { self.from } else { 1.0 };
                let t =
                    now.saturating_duration_since(started_at).as_secs_f64() / EASE.as_secs_f64();
                if t >= 1.0 {
                    to
                } else {
                    from + (to - from) * ease(t)
                }
            }
        }
    }

    /// Whether a zoom is showing or easing at `now`.
    pub fn is_active(&self, now: Instant) -> bool {
        self.level_at(now) > 1.0 + 1e-6 || self.target() > 1.0
    }

    fn target(&self) -> f64 {
        if self.to > 0.0 { self.to } else { 1.0 }
    }

    fn retarget(&mut self, to: f64, now: Instant, instant: bool) {
        let current = self.level_at(now);
        self.from = current;
        self.to = to;
        self.started_at = (!instant && (current - to).abs() > 1e-9).then_some(now);
    }

    /// Advance to `now` and return the tick's zoom, or `None` once it is
    /// all the way out. `pointer` is this tick's pointer in the source, if
    /// it is over it; off the source the view holds where it was. `view` is
    /// the visible area the zoom crops (the primary leg's).
    pub fn tick(
        &mut self,
        request: &FocusZoomRequest,
        pointer: Option<SourcePoint>,
        view: VisibleArea,
        now: Instant,
    ) -> Option<FocusZoomFrame> {
        let target = if request.on {
            clamp_level(request.level)
        } else {
            1.0
        };
        if (target - self.target()).abs() > 1e-9 {
            self.retarget(target, now, request.instant);
        }
        let dt = self
            .last_tick
            .map(|last| now.saturating_duration_since(last))
            .unwrap_or_default()
            .min(Duration::from_millis(250));
        self.last_tick = Some(now);
        if let Some(pointer) = pointer {
            self.pointer = Some(pointer);
        }
        let level = self.level_at(now);
        if level <= 1.0 + 1e-6 && target <= 1.0 {
            // All the way out: forget where it was, so the next press starts
            // from the pointer it reads then (or the middle), never from a
            // pointer the last zoom saw (Neon review, #3254).
            self.started_at = None;
            self.centre = None;
            self.pointer = None;
            return None;
        }
        let pointer = self.pointer.unwrap_or(SourcePoint::CENTRE);
        let centre = match self.centre {
            None => pointer,
            Some(_) if request.instant => pointer,
            Some(centre) if self.centring => {
                let tau = time_constant(request.follow).as_secs_f64();
                let alpha = 1.0 - (-dt.as_secs_f64() / tau).exp();
                SourcePoint {
                    x: centre.x + (pointer.x - centre.x) * alpha,
                    y: centre.y + (pointer.y - centre.y) * alpha,
                }
            }
            Some(centre) => SourcePoint {
                x: follow_axis(centre.x, pointer.x, view.width / level, request.follow, dt),
                y: follow_axis(centre.y, pointer.y, view.height / level, request.follow, dt),
            },
        };
        // Keep the remembered centre where the view can actually be, so a
        // pointer at the edge doesn't leave it far outside to drag back.
        let half_w = view.width / level / 2.0;
        let half_h = view.height / level / 2.0;
        let centre = SourcePoint {
            x: centre.x.clamp(
                view.left + half_w,
                (view.left + view.width - half_w).max(view.left + half_w),
            ),
            y: centre.y.clamp(
                view.top + half_h,
                (view.top + view.height - half_h).max(view.top + half_h),
            ),
        };
        self.centre = Some(centre);
        Some(FocusZoomFrame { level, centre })
    }

    /// Plan 274 S3: hold the view's centre on `point` (Point's Zoom look
    /// started from no zoom), so it eases in on the spot itself rather
    /// than drifting to it from the middle.
    fn pin(&mut self, point: SourcePoint) {
        self.centre = Some(point);
        self.pointer = Some(point);
    }

    /// Drop the zoom at once (a scene without a screen).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// What decides whether a zoom can run: the program scene, Hide screen and
/// a performance check, on a platform that can read the pointer.
#[derive(Debug, Clone, Copy)]
pub struct FocusZoomWorld<'a> {
    pub scene: Option<&'a Scene>,
    pub hidden: bool,
    pub benchmark: bool,
    /// Whether the pointer can be read over the scene's capture.
    pub pointer: crate::focus_zoom_pointer::PointerPlatform,
}

/// Why the zoom can't run right now, if it can't.
pub fn unavailable_reason(world: FocusZoomWorld<'_>) -> Option<&'static str> {
    let FocusZoomWorld {
        scene,
        hidden,
        benchmark,
        pointer,
    } = world;
    if pointer != crate::focus_zoom_pointer::PointerPlatform::Readable {
        Some(platform_reason(pointer))
    } else if benchmark {
        Some(BENCHMARK_REASON)
    } else if hidden {
        Some(HIDDEN_REASON)
    } else if scene.and_then(base_source_index).is_none() {
        Some(NO_SCREEN_REASON)
    } else {
        None
    }
}

/// The request and its animation, shared by the RPC and the render loop.
#[derive(Debug, Default)]
pub struct FocusZoomControl {
    state: StdMutex<FocusZoomState>,
}

#[derive(Debug, Default)]
struct FocusZoomState {
    request: FocusZoomRequest,
    /// How many hides had happened when the request was made: a later hide
    /// ends it, however late that hide gets here, and an earlier one never.
    asked_after_hides: u64,
    animator: FocusZoomAnimator,
    /// A debug-only pointer that replaces the real one (`test.focusZoom.pointer`).
    pointer_override: Option<SourcePoint>,
    /// The status clients last heard (`focusZoom.changed`), so a change the
    /// backend makes itself is told once and an unchanged one never.
    last_reported: Option<FocusZoomStatus>,
    /// Point's Zoom look began with no zoom showing: its spot is the view's
    /// centre for as long as it holds (plan 274 S3). Only that spot: a
    /// second mark elsewhere glides there rather than jumping (Neon review,
    /// #3280).
    pinned: Option<SourcePoint>,
    /// Point's Zoom look holds the zoom, with its own Reduce Motion, so
    /// the zoom it began cuts out as it cut in.
    point_instant: Option<bool>,
    /// A zoom only Point asked for is easing out: it eases out around its
    /// spot, never recentring on the pointer on the way (Mac check, #3282).
    point_easing_out: bool,
}

/// Plan 274 S3: a spot Point's Zoom look holds the zoom on, in place of
/// the pointer, while its mark holds. When it goes the user's own request
/// takes over again: a zoom that was on follows the pointer from the spot,
/// one that was off eases out around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusZoomTarget {
    pub point: SourcePoint,
    /// Reduce Motion (Point's): cut in and out.
    pub instant: bool,
}

/// What one render tick asks of the control.
pub struct FocusZoomTick<'a> {
    pub scene: Option<&'a Scene>,
    pub selection: Option<&'a SourceSelection>,
    pub hidden: bool,
    /// Point's Zoom look (plan 274 S3), while its mark holds.
    pub target: Option<FocusZoomTarget>,
    /// Point's Zoom mark went with its screen this tick: the zoom it began
    /// ends at once, not eased out over another picture.
    pub cut_out: bool,
    pub now: Instant,
}

/// The tick's answer: the zoom to draw, and whether the backend itself
/// turned the request off (so the caller tells the app).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FocusZoomTickResult {
    pub frame: Option<FocusZoomFrame>,
    pub turned_off: bool,
}

impl FocusZoomControl {
    fn lock(&self) -> std::sync::MutexGuard<'_, FocusZoomState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn request(&self) -> FocusZoomRequest {
        self.lock().request
    }

    /// [`Self::set_after`], before any hide.
    #[cfg(test)]
    pub fn set(&self, request: FocusZoomRequest) -> FocusZoomRequest {
        self.set_after(0, request)
    }

    /// Store a new request, made when `hides` hides had happened
    /// (`ScreenPrivacyView::span`); returns it as stored.
    pub fn set_after(&self, hides: u64, request: FocusZoomRequest) -> FocusZoomRequest {
        let mut state = self.lock();
        state.asked_after_hides = hides;
        state.request = FocusZoomRequest {
            level: clamp_level(request.level),
            ..request
        };
        state.request
    }

    pub fn set_pointer_override(&self, pointer: Option<SourcePoint>) {
        self.lock().pointer_override = pointer;
    }

    /// The debug pointer, which Point (plan 274) reads too.
    pub fn pointer_override(&self) -> Option<SourcePoint> {
        self.lock().pointer_override
    }

    /// Advance one tick. `read_pointer` is called only while a zoom shows
    /// or eases, and never while the debug override is set or Point's Zoom
    /// look holds the spot.
    pub fn tick(
        &self,
        tick: FocusZoomTick<'_>,
        read_pointer: impl FnOnce(&SourceSelection) -> Option<SourcePoint>,
    ) -> FocusZoomTickResult {
        let mut state = self.lock();
        // The zoom a Point mark began, ending this tick: it cuts out when
        // the mark asked for Reduce Motion or went with its screen.
        let point_ending_instant = match tick.target {
            Some(_) => None,
            None => state
                .point_instant
                .take()
                .map(|instant| instant || tick.cut_out),
        };
        if tick.target.is_some() || state.request.on {
            state.point_easing_out = false;
        } else if point_ending_instant.is_some() {
            state.point_easing_out = true;
        }
        match tick.target {
            None => state.pinned = None,
            Some(target) if state.pinned != Some(target.point) => {
                // A new spot pins only when no zoom shows yet; one that
                // replaces a showing zoom glides there.
                state.pinned = (!state.animator.is_active(tick.now)).then_some(target.point);
            }
            Some(_) => {}
        }
        if tick.target.is_none() && !state.request.on && !state.animator.is_active(tick.now) {
            state.point_easing_out = false;
            return FocusZoomTickResult::default();
        }
        let Some((scene, index)) = tick
            .scene
            .and_then(|scene| base_source_index(scene).map(|index| (scene, index)))
        else {
            // Nothing to zoom into: the zoom ends at once.
            let turned_off = state.request.on;
            state.request.on = false;
            state.animator.reset();
            return FocusZoomTickResult {
                frame: None,
                turned_off,
            };
        };
        if tick.hidden {
            // The hidden still is never zoomed into: the zoom ends at once.
            let turned_off = state.request.on;
            state.request.on = false;
            state.animator.reset();
            return FocusZoomTickResult {
                frame: None,
                turned_off,
            };
        }
        let (request, pointer) = match tick.target {
            // Point's Zoom look: in on the spot, at the user's level when
            // their zoom is on and 2× otherwise. The request is not changed,
            // so it is what clients see and what comes back after.
            Some(target) => {
                if state.pinned.is_some() {
                    state.animator.pin(target.point);
                }
                state.point_instant = Some(target.instant);
                (effective_request(state.request, target), Some(target.point))
            }
            None => (
                FocusZoomRequest {
                    // A zoom only Point asked for leaves the way it came.
                    instant: state.request.instant
                        || (!state.request.on && point_ending_instant == Some(true)),
                    ..state.request
                },
                // Easing out of Point's zoom: no pointer, so the view holds
                // on the spot it last centred.
                match state.pointer_override {
                    _ if state.point_easing_out => None,
                    Some(pointer) => Some(pointer),
                    None => tick.selection.and_then(read_pointer),
                },
            ),
        };
        let view = VisibleArea::of(&scene.sources[index].transform);
        state.animator.centring = tick.target.is_some();
        let frame = state.animator.tick(&request, pointer, view, tick.now);
        if frame.is_none() {
            state.point_easing_out = false;
        }
        FocusZoomTickResult {
            frame,
            turned_off: false,
        }
    }

    /// The status as clients see it. `on` is never true while the zoom
    /// can't run.
    pub fn status(&self, world: FocusZoomWorld<'_>) -> FocusZoomStatus {
        status_of(self.request(), world)
    }

    /// Bring the request in line with `world` right away (Hide screen, a
    /// scene without a screen, a performance check): a zoom that can't run
    /// is turned off now, not on the next tick, which may never come while
    /// no run draws. Returns the status when clients have not heard it yet.
    pub fn settle(&self, world: FocusZoomWorld<'_>) -> Option<FocusZoomStatus> {
        let mut state = self.lock();
        if unavailable_reason(world).is_some() && state.request.on {
            state.request.on = false;
            state.animator.reset();
        }
        let status = status_of(state.request, world);
        // No client has asked or been told yet (they ask with `.get` when
        // they connect): nothing to correct.
        let heard = state.last_reported.as_ref()?;
        if heard == &status {
            return None;
        }
        state.last_reported = Some(status.clone());
        Some(status)
    }

    /// [`Self::settle`] for the `hides`th hide, with `world` as it is now:
    /// it ends a zoom from before it even when the Show came before this ran,
    /// and leaves one asked for since that Show.
    pub fn settle_after_hide(
        &self,
        hides: u64,
        world: FocusZoomWorld<'_>,
    ) -> Option<FocusZoomStatus> {
        self.end_asked_before(hides);
        self.settle(world)
    }

    /// Turn off a zoom asked for before the `hides`th hide.
    pub fn end_asked_before(&self, hides: u64) {
        let mut state = self.lock();
        if state.request.on && state.asked_after_hides < hides {
            state.request.on = false;
            state.animator.reset();
        }
    }

    /// Note a status clients were just told (the RPC's own answer).
    pub fn reported(&self, status: &FocusZoomStatus) {
        self.lock().last_reported = Some(status.clone());
    }
}

/// The zoom a Point target asks for: on, at the user's own level when their
/// zoom is on (else the default 2×), cutting when either asks for Reduce
/// Motion.
fn effective_request(request: FocusZoomRequest, target: FocusZoomTarget) -> FocusZoomRequest {
    FocusZoomRequest {
        on: true,
        level: if request.on {
            request.level
        } else {
            DEFAULT_LEVEL
        },
        follow: request.follow,
        instant: request.instant || target.instant,
    }
}

fn status_of(request: FocusZoomRequest, world: FocusZoomWorld<'_>) -> FocusZoomStatus {
    let reason = unavailable_reason(world);
    FocusZoomStatus {
        on: request.on && reason.is_none(),
        level: request.level,
        follow: request.follow,
        available: reason.is_none(),
        unavailable_reason: reason.map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SceneSource;

    fn transform() -> SceneTransform {
        SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        }
    }

    fn source(id: &str, kind: SceneSourceKind) -> SceneSource {
        SceneSource {
            id: id.to_string(),
            name: id.to_string(),
            kind,
            device_id: None,
            transform: transform(),
            default_transform: transform(),
            visible: true,
            locked: false,
        }
    }

    fn scene(sources: Vec<SceneSource>) -> Scene {
        Scene {
            id: "scene".to_string(),
            name: "Scene".to_string(),
            sources,
            outputs: Vec::new(),
            background: None,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_zoom_keeps_the_aspect_and_centres_on_the_pointer() {
        let zoomed = zoomed_transform(&transform(), SourcePoint { x: 0.5, y: 0.5 }, 2.0);
        assert!(close(zoomed.crop_left, 0.25));
        assert!(close(zoomed.crop_right, 0.25));
        assert!(close(zoomed.crop_top, 0.25));
        assert!(close(zoomed.crop_bottom, 0.25));
        // Placement is untouched: only the crop changes.
        assert_eq!(
            (zoomed.x, zoomed.y, zoomed.width, zoomed.height),
            (0.0, 0.0, 1.0, 1.0)
        );
    }

    #[test]
    fn a_zoom_never_shows_past_the_edge_of_the_picture() {
        for (x, y) in [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (1.0, 0.0), (-3.0, 7.0)] {
            let zoomed = zoomed_transform(&transform(), SourcePoint { x, y }, 3.0);
            for side in [
                zoomed.crop_left,
                zoomed.crop_right,
                zoomed.crop_top,
                zoomed.crop_bottom,
            ] {
                assert!(side >= -1e-12, "{x},{y}: {side}");
            }
            assert!(close(1.0 - zoomed.crop_left - zoomed.crop_right, 1.0 / 3.0));
            assert!(close(1.0 - zoomed.crop_top - zoomed.crop_bottom, 1.0 / 3.0));
        }
    }

    #[test]
    fn a_zoom_stays_inside_the_users_own_crop() {
        let mut cropped = transform();
        cropped.crop_left = 0.2;
        cropped.crop_right = 0.2;
        cropped.crop_top = 0.1;
        let zoomed = zoomed_transform(&cropped, SourcePoint { x: 0.0, y: 0.0 }, 2.0);
        assert!(close(zoomed.crop_left, 0.2));
        assert!(close(zoomed.crop_top, 0.1));
        assert!(close(1.0 - zoomed.crop_left - zoomed.crop_right, 0.3));
        assert!(close(1.0 - zoomed.crop_top - zoomed.crop_bottom, 0.45));
    }

    #[test]
    fn no_zoom_at_one_or_below() {
        let t = transform();
        assert_eq!(zoomed_transform(&t, SourcePoint::CENTRE, 1.0), t);
        assert_eq!(zoomed_transform(&t, SourcePoint::CENTRE, f64::NAN), t);
    }

    #[test]
    fn levels_are_clamped() {
        assert_eq!(clamp_level(10.0), MAX_LEVEL);
        assert_eq!(clamp_level(1.0), MIN_LEVEL);
        assert_eq!(clamp_level(f64::INFINITY), DEFAULT_LEVEL);
        assert_eq!(clamp_level(2.0), 2.0);
    }

    #[test]
    fn the_camera_is_never_zoomed() {
        let mut s = scene(vec![
            source("camera", SceneSourceKind::Camera),
            source("screen", SceneSourceKind::Screen),
        ]);
        apply_to_scene(
            &mut s,
            FocusZoomFrame {
                level: 2.0,
                centre: SourcePoint::CENTRE,
            },
        );
        assert_eq!(s.sources[0].transform, transform());
        assert!(close(s.sources[1].transform.crop_left, 0.25));
        let mut camera_only = scene(vec![source("camera", SceneSourceKind::Camera)]);
        let before = camera_only.clone();
        apply_to_scene(
            &mut camera_only,
            FocusZoomFrame {
                level: 2.0,
                centre: SourcePoint::CENTRE,
            },
        );
        assert_eq!(camera_only, before);
    }

    #[test]
    fn a_hidden_source_is_not_the_base() {
        let mut hidden = source("screen", SceneSourceKind::Screen);
        hidden.visible = false;
        let s = scene(vec![hidden, source("window", SceneSourceKind::Window)]);
        assert_eq!(base_source_index(&s), Some(1));
    }

    #[test]
    fn the_still_zone_holds_small_moves() {
        let view = 0.5;
        let dt = Duration::from_millis(16);
        // Calm: 60 % of a half-wide view, so ±0.15 around the centre holds.
        assert_eq!(follow_axis(0.5, 0.64, view, FocusZoomFollow::Calm, dt), 0.5);
        assert!(follow_axis(0.5, 0.64, view, FocusZoomFollow::Tight, dt) > 0.5);
    }

    #[test]
    fn the_follow_is_frame_rate_independent() {
        let pointer = 0.95;
        let view = 0.5;
        let mut at_30 = 0.5;
        for _ in 0..30 {
            at_30 = follow_axis(
                at_30,
                pointer,
                view,
                FocusZoomFollow::Calm,
                Duration::from_secs_f64(1.0 / 30.0),
            );
        }
        let mut at_60 = 0.5;
        for _ in 0..60 {
            at_60 = follow_axis(
                at_60,
                pointer,
                view,
                FocusZoomFollow::Calm,
                Duration::from_secs_f64(1.0 / 60.0),
            );
        }
        assert!((at_30 - at_60).abs() < 0.01, "{at_30} vs {at_60}");
        // After a second the pointer is back at the still zone's edge.
        assert!((at_30 - (pointer - view * 0.6 / 2.0)).abs() < 0.01);
    }

    fn whole() -> VisibleArea {
        VisibleArea::of(&transform())
    }

    #[test]
    fn the_zoom_eases_in_and_lands_exactly_on_its_level() {
        let mut animator = FocusZoomAnimator::default();
        let start = Instant::now();
        let request = FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        };
        let first = animator
            .tick(&request, Some(SourcePoint::CENTRE), whole(), start)
            .expect("zooming");
        assert!(
            close(first.level, 1.0),
            "starts from no zoom: {}",
            first.level
        );
        let half = animator
            .tick(&request, None, whole(), start + EASE / 2)
            .expect("zooming");
        assert!(half.level > 1.0 && half.level < 2.0);
        let done = animator
            .tick(&request, None, whole(), start + EASE)
            .expect("zoomed");
        assert_eq!(done.level, 2.0);
    }

    #[test]
    fn the_zoom_eases_out_and_then_stops_drawing() {
        let mut animator = FocusZoomAnimator::default();
        let start = Instant::now();
        let on = FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        };
        animator.tick(&on, Some(SourcePoint::CENTRE), whole(), start);
        animator.tick(&on, None, whole(), start + EASE);
        let off = FocusZoomRequest::default();
        let out = animator
            .tick(
                &off,
                None,
                whole(),
                start + EASE + Duration::from_millis(100),
            )
            .expect("still easing out");
        assert!(out.level > 1.0 && out.level <= 2.0);
        assert!(
            animator
                .tick(&off, None, whole(), start + EASE * 3)
                .is_none()
        );
        assert!(!animator.is_active(start + EASE * 3));
    }

    #[test]
    fn an_instant_request_cuts_in() {
        let mut animator = FocusZoomAnimator::default();
        let request = FocusZoomRequest {
            on: true,
            instant: true,
            ..FocusZoomRequest::default()
        };
        let frame = animator
            .tick(
                &request,
                Some(SourcePoint { x: 0.1, y: 0.9 }),
                whole(),
                Instant::now(),
            )
            .expect("zoomed");
        assert_eq!(frame.level, 2.0);
        // The centre is kept where a 2× view fits.
        assert!(close(frame.centre.x, 0.25));
        assert!(close(frame.centre.y, 0.75));
    }

    #[test]
    fn the_view_holds_when_the_pointer_leaves_the_source() {
        let mut animator = FocusZoomAnimator::default();
        let start = Instant::now();
        let request = FocusZoomRequest {
            on: true,
            instant: true,
            ..FocusZoomRequest::default()
        };
        let a = animator
            .tick(
                &request,
                Some(SourcePoint { x: 0.3, y: 0.3 }),
                whole(),
                start,
            )
            .expect("zoomed");
        let b = animator
            .tick(&request, None, whole(), start + Duration::from_millis(500))
            .expect("zoomed");
        assert_eq!(a.centre, b.centre);
    }

    #[test]
    fn hide_screen_turns_the_zoom_off_and_says_so() {
        let control = FocusZoomControl::default();
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let result = control.tick(
            FocusZoomTick {
                scene: Some(&s),
                selection: None,
                hidden: true,
                target: None,
                cut_out: false,
                now: Instant::now(),
            },
            |_| None,
        );
        assert!(result.turned_off);
        assert!(!control.request().on);
    }

    #[test]
    fn a_scene_without_a_screen_ends_the_zoom() {
        let control = FocusZoomControl::default();
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let s = scene(vec![source("camera", SceneSourceKind::Camera)]);
        let result = control.tick(
            FocusZoomTick {
                scene: Some(&s),
                selection: None,
                hidden: false,
                target: None,
                cut_out: false,
                now: Instant::now(),
            },
            |_| panic!("no pointer read without a screen"),
        );
        assert_eq!(result.frame, None);
        assert!(result.turned_off);
        assert!(!control.request().on);
    }

    #[test]
    fn the_pointer_is_read_only_while_zooming() {
        let control = FocusZoomControl::default();
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let selection = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:screencapturekit:1".to_string()),
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        let idle = control.tick(
            FocusZoomTick {
                scene: Some(&s),
                selection: Some(&selection),
                hidden: false,
                target: None,
                cut_out: false,
                now: Instant::now(),
            },
            |_| panic!("idle ticks never read the pointer"),
        );
        assert_eq!(idle, FocusZoomTickResult::default());
        control.set(FocusZoomRequest {
            on: true,
            instant: true,
            ..FocusZoomRequest::default()
        });
        let mut read = false;
        let zoomed = control.tick(
            FocusZoomTick {
                scene: Some(&s),
                selection: Some(&selection),
                hidden: false,
                target: None,
                cut_out: false,
                now: Instant::now(),
            },
            |_| {
                read = true;
                Some(SourcePoint { x: 0.75, y: 0.25 })
            },
        );
        assert!(read);
        assert_eq!(
            zoomed.frame.map(|frame| frame.centre),
            Some(SourcePoint { x: 0.75, y: 0.25 })
        );
    }

    #[test]
    fn the_debug_pointer_replaces_the_real_one() {
        let control = FocusZoomControl::default();
        control.set(FocusZoomRequest {
            on: true,
            instant: true,
            ..FocusZoomRequest::default()
        });
        control.set_pointer_override(Some(SourcePoint { x: 0.25, y: 0.25 }));
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let selection = SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: true,
        };
        let result = control.tick(
            FocusZoomTick {
                scene: Some(&s),
                selection: Some(&selection),
                hidden: false,
                target: None,
                cut_out: false,
                now: Instant::now(),
            },
            |_| panic!("the override wins"),
        );
        assert_eq!(
            result.frame.map(|frame| frame.centre),
            Some(SourcePoint { x: 0.25, y: 0.25 })
        );
    }

    fn world(
        scene: Option<&Scene>,
        hidden: bool,
        benchmark: bool,
        platform: bool,
    ) -> FocusZoomWorld<'_> {
        FocusZoomWorld {
            scene,
            hidden,
            benchmark,
            pointer: if platform {
                crate::focus_zoom_pointer::PointerPlatform::Readable
            } else {
                crate::focus_zoom_pointer::PointerPlatform::Unsupported
            },
        }
    }

    #[test]
    fn status_names_why_it_cannot_run() {
        let control = FocusZoomControl::default();
        let camera_only = scene(vec![source("camera", SceneSourceKind::Camera)]);
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let reason = |world| control.status(world).unavailable_reason;
        assert_eq!(
            reason(world(Some(&camera_only), false, false, true)).as_deref(),
            Some(NO_SCREEN_REASON)
        );
        assert_eq!(
            reason(world(Some(&with_screen), true, false, true)).as_deref(),
            Some(HIDDEN_REASON)
        );
        assert_eq!(
            reason(world(Some(&with_screen), false, true, true)).as_deref(),
            Some(BENCHMARK_REASON)
        );
        assert_eq!(
            reason(world(Some(&with_screen), false, false, false)).as_deref(),
            Some(PLATFORM_REASON)
        );
        assert_eq!(
            platform_reason(crate::focus_zoom_pointer::PointerPlatform::SharedWindow),
            SHARED_WINDOW_REASON
        );
        assert_eq!(
            platform_reason(crate::focus_zoom_pointer::PointerPlatform::Wayland),
            WAYLAND_REASON
        );
        assert_eq!(
            platform_reason(crate::focus_zoom_pointer::PointerPlatform::Unsupported),
            PLATFORM_REASON
        );
        let ready = control.status(world(Some(&with_screen), false, false, true));
        assert!(ready.available);
        assert_eq!(ready.level, DEFAULT_LEVEL);
    }

    #[test]
    fn a_zoom_that_cannot_run_is_never_reported_on() {
        let control = FocusZoomControl::default();
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let status = control.status(world(Some(&with_screen), true, false, true));
        assert!(!status.on && !status.available);
    }

    #[test]
    fn settling_turns_the_zoom_off_without_a_tick_and_tells_once() {
        let control = FocusZoomControl::default();
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let camera_only = scene(vec![source("camera", SceneSourceKind::Camera)]);
        let on = control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        control.reported(&status_of(
            on,
            world(Some(&with_screen), false, false, true),
        ));
        // Nothing changed: nothing to tell.
        assert_eq!(
            control.settle(world(Some(&with_screen), false, false, true)),
            None
        );
        // Hide screen while no run ticks: off now, said once.
        let hidden = control
            .settle(world(Some(&with_screen), true, false, true))
            .expect("told");
        assert!(!hidden.on && !hidden.available);
        assert!(!control.request().on);
        assert_eq!(
            control.settle(world(Some(&with_screen), true, false, true)),
            None
        );
        // Show: available again, still off (Show never re-engages a zoom).
        let shown = control
            .settle(world(Some(&with_screen), false, false, true))
            .expect("told");
        assert!(shown.available && !shown.on);
        // A camera-only scene and a performance check do the same.
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let camera = control
            .settle(world(Some(&camera_only), false, false, true))
            .expect("told");
        assert_eq!(camera.unavailable_reason.as_deref(), Some(NO_SCREEN_REASON));
        assert!(!control.request().on);
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let check = control
            .settle(world(Some(&with_screen), false, true, true))
            .expect("told");
        assert_eq!(check.unavailable_reason.as_deref(), Some(BENCHMARK_REASON));
        assert!(!control.request().on);
    }

    /// A hide ends a zoom for good, even when the Show came before the hide's
    /// settling got to run: the app hears a zoom that is off and can run.
    #[test]
    fn a_hide_ends_the_zoom_even_when_the_show_came_first() {
        let control = FocusZoomControl::default();
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        let shown = world(Some(&with_screen), false, false, true);
        control.reported(&control.status(shown));
        let told = control.settle_after_hide(1, shown).expect("told");
        assert!(told.available && !told.on, "the zoom came back: {told:?}");
        assert!(!control.request().on);
        // Still hidden: off, and it can't run.
        let hidden = world(Some(&with_screen), true, false, true);
        let told = control.settle_after_hide(2, hidden).expect("told");
        assert!(!told.available && !told.on);
    }

    /// A hide's settling can wait behind a start. A zoom the streamer asked
    /// for after the Show is not that hide's to end; the next hide ends it.
    #[test]
    fn a_late_hide_never_ends_a_zoom_asked_for_after_the_show() {
        let control = FocusZoomControl::default();
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let shown = world(Some(&with_screen), false, false, true);
        let on = FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        };
        control.set_after(1, on);
        control.reported(&control.status(shown));
        assert_eq!(control.settle_after_hide(1, shown), None);
        assert!(control.request().on, "the first hide ended the later zoom");
        assert!(!control.settle_after_hide(2, shown).expect("told").on);
        assert!(!control.request().on);
    }

    #[test]
    fn settling_is_silent_until_a_client_has_heard_a_status() {
        let control = FocusZoomControl::default();
        let with_screen = scene(vec![source("screen", SceneSourceKind::Screen)]);
        assert_eq!(
            control.settle(world(Some(&with_screen), true, false, true)),
            None
        );
        let heard = control.status(world(Some(&with_screen), false, false, true));
        control.reported(&heard);
        assert!(
            control
                .settle(world(Some(&with_screen), true, false, true))
                .is_some()
        );
    }

    #[test]
    fn a_new_zoom_never_starts_from_the_last_zooms_pointer() {
        let mut animator = FocusZoomAnimator::default();
        let start = Instant::now();
        let on = FocusZoomRequest {
            on: true,
            instant: true,
            ..FocusZoomRequest::default()
        };
        animator.tick(&on, Some(SourcePoint { x: 0.9, y: 0.9 }), whole(), start);
        let off = FocusZoomRequest {
            instant: true,
            ..FocusZoomRequest::default()
        };
        assert!(animator.tick(&off, None, whole(), start).is_none());
        // Pressed again with the pointer off the screen: the middle.
        let again = animator
            .tick(&on, None, whole(), start + Duration::from_secs(1))
            .expect("zoomed");
        assert_eq!(again.centre, SourcePoint::CENTRE);
    }

    /// Plan 274 S3: Point's Zoom look holds the zoom on its spot while the
    /// mark holds, then hands back. With the user's zoom off it eases in to
    /// 2× on the spot (never reading the pointer) and back out after; the
    /// request clients see never changes.
    #[test]
    fn a_point_target_zooms_in_on_its_spot_and_hands_back_off() {
        let control = FocusZoomControl::default();
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let spot = SourcePoint { x: 0.7, y: 0.6 };
        let start = Instant::now();
        let tick = |target: Option<FocusZoomTarget>, at: Duration| {
            control.tick(
                FocusZoomTick {
                    scene: Some(&s),
                    selection: None,
                    hidden: false,
                    target,
                    cut_out: false,
                    now: start + at,
                },
                |_| panic!("the spot, not the pointer"),
            )
        };
        let target = Some(FocusZoomTarget {
            point: spot,
            instant: false,
        });
        let first = tick(target, Duration::ZERO).frame.expect("easing in");
        assert!((first.level - 1.0).abs() < 1e-9);
        // Half way in, the view is already on the spot (as far as the
        // picture's edge allows at that level).
        let half = tick(target, EASE / 2).frame.expect("easing in");
        assert!(half.level > 1.0 && half.level < DEFAULT_LEVEL);
        assert!(
            half.centre.x > 0.6 && half.centre.y > 0.55,
            "{:?}",
            half.centre
        );
        let held = tick(target, EASE * 2).frame.expect("zoomed");
        assert!((held.level - DEFAULT_LEVEL).abs() < 1e-9);
        assert_eq!(held.centre, spot);
        assert!(!control.request().on, "the user's request is untouched");
        // The mark is gone: back out around the spot, then nothing.
        let handed = Duration::from_millis(50);
        tick(None, EASE * 2 + handed).frame.expect("starting out");
        let easing = tick(None, EASE * 2 + handed + EASE / 2)
            .frame
            .expect("easing out");
        assert!(easing.level > 1.0 && easing.level < DEFAULT_LEVEL);
        assert!(
            easing.centre.x > 0.6 && easing.centre.y > 0.55,
            "around the spot"
        );
        assert_eq!(tick(None, EASE * 4).frame, None);
        // Reduce Motion cuts straight in.
        let cut = tick(
            Some(FocusZoomTarget {
                point: spot,
                instant: true,
            }),
            EASE * 5,
        )
        .frame
        .expect("cut in");
        assert!((cut.level - DEFAULT_LEVEL).abs() < 1e-9);
        // …and straight out when it goes (Neon review, #3280).
        assert_eq!(tick(None, EASE * 5 + Duration::from_millis(16)).frame, None);
    }

    /// Mac check (#3282): a zoom only Point asked for eases out from its
    /// spot, never recentring on the pointer, which is read again only once
    /// the zoom is all the way out.
    #[test]
    fn a_point_zoom_eases_out_from_its_spot_not_the_pointer() {
        let control = FocusZoomControl::default();
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let selection = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:test:1".to_string()),
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        let spot = SourcePoint { x: 0.7, y: 0.6 };
        let far = SourcePoint { x: 0.1, y: 0.1 };
        let reads = std::cell::Cell::new(0);
        let start = Instant::now();
        let tick = |target: Option<FocusZoomTarget>, at: Duration| {
            control.tick(
                FocusZoomTick {
                    scene: Some(&s),
                    selection: Some(&selection),
                    hidden: false,
                    target,
                    cut_out: false,
                    now: start + at,
                },
                |_| {
                    reads.set(reads.get() + 1);
                    Some(far)
                },
            )
        };
        let target = Some(FocusZoomTarget {
            point: spot,
            instant: false,
        });
        tick(target, Duration::ZERO);
        let held = tick(target, EASE * 2).frame.expect("zoomed");
        assert_eq!(held.centre, spot);
        // The mark goes; the pointer is far away.
        let out = EASE * 2 + Duration::from_millis(16);
        let mut at = out;
        while at < out + EASE {
            let frame = tick(None, at).frame.expect("easing out");
            // Only the picture's edge moves it (towards the middle as the
            // view widens), never towards the pointer.
            assert!(
                frame.centre.x >= 0.5 - 1e-9 && frame.centre.y >= 0.5 - 1e-9,
                "{:?} at {at:?}",
                frame.centre
            );
            at += Duration::from_millis(33);
        }
        assert_eq!(reads.get(), 0, "the pointer is not read on the way out");
        assert_eq!(tick(None, out + EASE * 2).frame, None);
        // All the way out: the user's own zoom reads the pointer again.
        control.set(FocusZoomRequest {
            on: true,
            ..FocusZoomRequest::default()
        });
        tick(None, out + EASE * 3);
        assert!(reads.get() > 0);
    }

    /// A second Zoom mark elsewhere, while the first still holds, glides
    /// the view there rather than jumping; a mark that goes with its screen
    /// cuts the zoom out even without Reduce Motion (Neon review, #3280).
    #[test]
    fn a_second_spot_glides_and_a_mark_gone_with_its_screen_cuts_out() {
        let control = FocusZoomControl::default();
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let first = SourcePoint { x: 0.3, y: 0.3 };
        let second = SourcePoint { x: 0.7, y: 0.7 };
        let start = Instant::now();
        let tick = |target: Option<SourcePoint>, cut_out: bool, at: Duration| {
            control.tick(
                FocusZoomTick {
                    scene: Some(&s),
                    selection: None,
                    hidden: false,
                    target: target.map(|point| FocusZoomTarget {
                        point,
                        instant: false,
                    }),
                    cut_out,
                    now: start + at,
                },
                |_| panic!("the spot, not the pointer"),
            )
        };
        tick(Some(first), false, Duration::ZERO);
        let held = tick(Some(first), false, EASE * 2).frame.expect("zoomed");
        assert_eq!(held.centre, first);
        let moving = tick(Some(second), false, EASE * 2 + Duration::from_millis(16))
            .frame
            .expect("zoomed");
        assert!(
            moving.centre.x < second.x - 0.05 && moving.centre.y < second.y - 0.05,
            "glides, never jumps: {:?}",
            moving.centre
        );
        let mut settled = moving;
        for step in 2..=300_u32 {
            settled = tick(
                Some(second),
                false,
                EASE * 2 + Duration::from_millis(16) * step,
            )
            .frame
            .expect("zoomed");
        }
        // …and centres on it, as the first spot was.
        assert!(
            (settled.centre.x - second.x).abs() < 0.01
                && (settled.centre.y - second.y).abs() < 0.01,
            "{:?}",
            settled.centre
        );
        // The screen changed and the mark went with it: out at once.
        let gone = EASE * 2 + Duration::from_millis(16) * 301;
        assert_eq!(tick(None, true, gone).frame, None);
    }

    /// With the user's zoom on, the target keeps their level and glides the
    /// view to the spot; after it the zoom stays on and follows the pointer
    /// again.
    #[test]
    fn a_point_target_hands_a_zoom_that_was_on_back_to_the_pointer() {
        let control = FocusZoomControl::default();
        control.set(FocusZoomRequest {
            on: true,
            level: 3.0,
            instant: true,
            ..FocusZoomRequest::default()
        });
        let s = scene(vec![source("screen", SceneSourceKind::Screen)]);
        let pointer = SourcePoint { x: 0.3, y: 0.3 };
        let spot = SourcePoint { x: 0.7, y: 0.6 };
        control.set_pointer_override(Some(pointer));
        let start = Instant::now();
        let tick = |target: Option<FocusZoomTarget>, at: Duration| {
            control
                .tick(
                    FocusZoomTick {
                        scene: Some(&s),
                        selection: None,
                        hidden: false,
                        target,
                        cut_out: false,
                        now: start + at,
                    },
                    |_| None,
                )
                .frame
                .expect("zoomed")
        };
        assert_eq!(tick(None, Duration::ZERO).centre, pointer);
        let on_spot = tick(
            Some(FocusZoomTarget {
                point: spot,
                instant: false,
            }),
            Duration::from_millis(16),
        );
        assert!((on_spot.level - 3.0).abs() < 1e-9, "the user's level");
        assert_eq!(on_spot.centre, spot);
        let back = tick(None, Duration::from_millis(32));
        assert!((back.level - 3.0).abs() < 1e-9, "still on");
        assert_eq!(back.centre, pointer, "following the pointer again");
        assert!(control.request().on);
    }
}

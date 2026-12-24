//! Plan 261 S2: present only what changed.
//!
//! A Preview-only run whose picture would be the one it published last holds
//! that picture: the tick composes nothing, publishes nothing and sends no
//! `preview.frameReady`, so the app presents nothing either. A heartbeat
//! composes and publishes once a second regardless, which keeps the
//! Preview's presenting watch and every reader of the latest frame fed.
//!
//! The picture is judged unchanged only when every input the tick draws is
//! the same as on the last published tick ([`UnchangedTickKey`]): the canvas,
//! the scene as drawn this tick (after transitions, the editor draft and the
//! plan 210 leg hold), each live source's frame, the takeover and background
//! images, every overlay raster and every banner draw (with its fade).
//!
//! A layer that can change with no input changing makes the tick
//! [`TickMotion::Animated`], and an animated tick always composes: a live
//! background, a scene transition in flight, a Scene editor draft, the Buddy
//! (its sprite runs on a clock), a visible test pattern (it moves with the
//! frame sequence), and a leg waiting on a new capture (it cuts over on a
//! timer). So does any run that feeds something with a cadence of its own:
//! an encoder, a stream or ISO leg, a capture lease (Clips' ring included),
//! a performance check, Videorc Camera's pixel demand, or an agent waiting
//! for a picture.
//!
//! Plan 272 adds Windows, where GPUI reads the picture from the CPU preview
//! ring. The ring only shows frames, so its demand is counted apart from the
//! cadence readers' (`DisplayDemand`). The first Windows rollout is narrow
//! ([`HoldPlatform`]): a run the ring reads, whose scene draws no camera,
//! screen or window. Elsewhere the hold is off (unmeasured there).
//!
//! `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` turns the hold off (A/B, diagnosis).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{
    BannerDraw, CompositorBackend, CompositorImageSource, CompositorMetalTargetHandoff,
    CompositorSceneSnapshot, ProgramLegSource,
};
use crate::captions::{CaptionOverlay, OverlayPlacement};
use crate::overlay_layout::OverlayRect;

/// The longest a held picture goes without a fresh compose and publish.
/// Under the Preview watchdog's three 750 ms ticks without a new frame.
pub(super) const UNCHANGED_HEARTBEAT: Duration = Duration::from_secs(1);

/// The environment switch that turns the hold off.
pub(super) const ALWAYS_COMPOSE_ENV: &str = "VIDEORC_COMPOSITOR_ALWAYS_COMPOSE";

fn always_compose() -> bool {
    static ALWAYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALWAYS.get_or_init(|| {
        std::env::var(ALWAYS_COMPOSE_ENV)
            .ok()
            .is_some_and(|value| value == "1")
    })
}

/// Whether this run may hold an unchanged picture at all: a Preview-only
/// run with nothing reading its frames at a cadence of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HoldEligibility {
    pub native_preview_only: bool,
    pub capture_leased: bool,
    pub benchmark: bool,
    /// A reader with a cadence of its own needs CPU pixels every tick
    /// (Videorc Camera).
    pub pixel_demanded: bool,
    pub picture_waiters: bool,
    /// The Preview reads its pixels from the CPU ring.
    pub display_demanded: bool,
    /// The scene draws a camera, a screen or a window, whether or not it has
    /// a frame yet.
    pub live_source: bool,
}

/// Where the hold runs, and with what limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldPlatform {
    /// The native layer: any scene, never while the CPU ring reads.
    MacOs,
    /// The CPU ring (plan 272): static scenes only.
    Windows,
    Unmeasured,
}

impl HoldPlatform {
    pub(super) const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Unmeasured
    };
}

impl HoldEligibility {
    pub(super) fn allows_hold(self, platform: HoldPlatform) -> bool {
        self.native_preview_only
            && !self.capture_leased
            && !self.benchmark
            && !self.pixel_demanded
            && !self.picture_waiters
            && match platform {
                HoldPlatform::MacOs => !self.display_demanded,
                HoldPlatform::Windows => self.display_demanded && !self.live_source,
                HoldPlatform::Unmeasured => false,
            }
    }
}

/// The layers that change on their own, with no input changing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct TickMotion {
    pub live_background: bool,
    pub transition_in_flight: bool,
    pub editor_draft: bool,
    pub buddy: bool,
    pub test_pattern: bool,
    pub leg_waiting_on_capture: bool,
}

impl TickMotion {
    pub(super) fn animated(self) -> bool {
        self.live_background
            || self.transition_in_flight
            || self.editor_draft
            || self.buddy
            || self.test_pattern
            || self.leg_waiting_on_capture
    }
}

/// One live source frame as drawn: its sequence, its capture time (unique
/// per frame, so a restarted source's sequence cannot alias) and, for the
/// camera, whether it was past the staleness cutoff (the render then draws
/// the placeholder).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SourceFrameIdentity {
    pub sequence: u64,
    pub captured_at: Instant,
    pub stale: bool,
}

/// An image by identity. The key holds the pixel `Arc`s, so an address can
/// never be reused by another image while it is compared.
#[derive(Debug, Clone)]
pub(super) struct ImageIdentity {
    image_path: String,
    file_revision: Option<String>,
    content_revision: u64,
    size: (Option<u32>, Option<u32>),
    state: String,
    rgba: Option<Arc<Vec<u8>>>,
    bgra: Option<Arc<Vec<u8>>>,
}

impl ImageIdentity {
    pub(super) fn of(source: &CompositorImageSource) -> Self {
        Self {
            image_path: source.image_path.clone(),
            file_revision: source.file_revision.clone(),
            content_revision: source.content_revision,
            size: (source.width, source.height),
            state: source.state.clone(),
            rgba: source.rgba.clone(),
            bgra: source.bgra.clone(),
        }
    }
}

fn same_pixels(left: &Option<Arc<Vec<u8>>>, right: &Option<Arc<Vec<u8>>>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        _ => false,
    }
}

impl PartialEq for ImageIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.image_path == other.image_path
            && self.file_revision == other.file_revision
            && self.content_revision == other.content_revision
            && self.size == other.size
            && self.state == other.state
            && same_pixels(&self.rgba, &other.rgba)
            && same_pixels(&self.bgra, &other.bgra)
    }
}

/// An overlay raster (captions, the highlight card, the chat box, the
/// Buddy's bubble) by identity, holding its pixels.
#[derive(Debug, Clone)]
pub(super) struct OverlayIdentity {
    slot: &'static str,
    rgba: Arc<Vec<u8>>,
    bgra: Arc<Vec<u8>>,
    size: (u32, u32),
    placement: OverlayPlacement,
    revision: u64,
}

impl OverlayIdentity {
    pub(super) fn of(slot: &'static str, overlay: &CaptionOverlay) -> Self {
        Self {
            slot,
            rgba: Arc::clone(&overlay.rgba),
            bgra: Arc::clone(&overlay.bgra),
            size: (overlay.width, overlay.height),
            placement: overlay.placement,
            revision: overlay.revision,
        }
    }
}

impl PartialEq for OverlayIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
            && Arc::ptr_eq(&self.rgba, &other.rgba)
            && Arc::ptr_eq(&self.bgra, &other.bgra)
            && self.size == other.size
            && self.placement == other.placement
            && self.revision == other.revision
    }
}

/// One banner draw by identity: its bitmap (an HTML banner's latest page
/// frame is a new `Arc` per frame), where it draws and its fade.
#[derive(Debug, Clone)]
pub(super) struct BannerIdentity {
    bitmap: Arc<crate::banner_prepare::BannerBitmap>,
    slot: u64,
    image: (u32, u32),
    rect: OverlayRect,
    opacity_bits: u32,
    scales_to_rect: bool,
}

impl BannerIdentity {
    pub(super) fn of(draw: &BannerDraw) -> Self {
        Self {
            bitmap: Arc::clone(&draw.bitmap),
            slot: draw.slot,
            image: draw.image,
            rect: draw.rect,
            opacity_bits: draw.opacity.to_bits(),
            scales_to_rect: draw.scales_to_rect,
        }
    }
}

impl PartialEq for BannerIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bitmap, &other.bitmap)
            && self.slot == other.slot
            && self.image == other.image
            && self.rect == other.rect
            && self.opacity_bits == other.opacity_bits
            && self.scales_to_rect == other.scales_to_rect
    }
}

/// Everything a held tick's picture is drawn from.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct UnchangedTickKey {
    pub canvas: (u32, u32),
    pub snapshot: Option<CompositorSceneSnapshot>,
    pub camera: Option<SourceFrameIdentity>,
    /// Every other open camera the scene names (plan 279), by capture: a new
    /// picture from any of them is a change.
    pub other_cameras: Vec<(u64, SourceFrameIdentity)>,
    pub screen: Option<SourceFrameIdentity>,
    pub active_image: Option<ImageIdentity>,
    pub background_image: Option<ImageIdentity>,
    pub overlays: Vec<OverlayIdentity>,
    /// Per leg (primary, then the program's), bottom to top.
    pub banners: Vec<Vec<BannerIdentity>>,
    pub program_leg_planned: bool,
    pub presenting: bool,
    /// How many times the CPU ring was opened: a new reader gets a fresh
    /// picture, even one that closed and opened between two ticks.
    pub display_opens: u32,
    /// Hide screen's state and span: both edges compose at once.
    pub screen_privacy: (bool, u64),
}

/// What a held tick reports in place of a compose: the last published
/// tick's backend and Preview handoff, so a status window that ends on a
/// held tick reads the same as one that ends on a published one.
#[derive(Debug, Clone)]
pub(super) struct PublishedEcho {
    pub compositor_backend: CompositorBackend,
    pub compositor_fallback_reason: Option<String>,
    pub metal_target_handoff: Option<CompositorMetalTargetHandoff>,
    pub program_leg_published: bool,
    pub program_leg_source: ProgramLegSource,
}

/// How long this backend has held pictures on purpose, in all. Each picture
/// carries it, and the presenter takes what came on top since the last picture
/// it showed off its gap between the two: on a still screen that gap is a second
/// by design, and says nothing about how it presents. A total, so that a picture
/// nobody showed takes no held time with it, and one for all runs, so that a run
/// that ends on a held picture doesn't either.
#[derive(Debug, Clone, Default)]
pub(super) struct HeldTotal(Arc<AtomicU64>);

impl HeldTotal {
    fn add(&self, held: Duration) {
        self.0.fetch_add(held.as_nanos() as u64, Ordering::Relaxed);
    }

    pub(super) fn get(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::Relaxed))
    }
}

/// The run's memory of its last published tick.
#[derive(Debug, Clone, Default)]
pub(super) struct UnchangedTicks {
    /// Set by the run loop. Direct calls of the publish path (the tests)
    /// compose every tick, as before.
    pub enabled: bool,
    /// The app takes each picture by lease, and is refused one of a scene that
    /// is no longer the committed one (`select_presented_frame`).
    pub leased: bool,
    last: Option<(UnchangedTickKey, Instant, PublishedEcho)>,
    held: u64,
    /// The last tick that published or held: where a held tick's time starts.
    last_tick_at: Option<Instant>,
    held_total: HeldTotal,
}

/// The most one held tick may account for. A longer wait for a tick is the
/// compositor's own stall.
const HELD_TICK_MAX: Duration = Duration::from_millis(100);

impl UnchangedTicks {
    pub(super) fn for_run(held_total: HeldTotal) -> Self {
        Self {
            enabled: !always_compose(),
            leased: cfg!(target_os = "macos"),
            held_total,
            ..Self::default()
        }
    }

    /// A run's memory with the hold on, whatever the environment says.
    #[cfg(test)]
    pub(super) fn enabled_for_test() -> Self {
        Self {
            enabled: true,
            leased: true,
            ..Self::default()
        }
    }

    /// Whether this tick holds the last picture. `key` is `None` when the
    /// tick may not hold (ineligible run or an animated layer). A source that
    /// hangs looks still too: Health sees it by the age of its picture.
    pub(super) fn hold(
        &mut self,
        key: Option<&UnchangedTickKey>,
        now: Instant,
    ) -> Option<PublishedEcho> {
        if !self.enabled {
            return None;
        }
        let Some(key) = key else {
            // Forget the last picture: what an animated tick draws is not
            // what it would draw a moment later.
            self.last = None;
            return None;
        };
        let (last_key, published_at, echo) = self.last.as_ref()?;
        if now.saturating_duration_since(*published_at) >= UNCHANGED_HEARTBEAT || last_key != key {
            return None;
        }
        self.held = self.held.saturating_add(1);
        let echo = echo.clone();
        self.count_as_held(now);
        Some(echo)
    }

    /// The app stays on the picture it has this tick, on purpose.
    fn count_as_held(&mut self, now: Instant) {
        if let Some(at) = self.last_tick_at.replace(now) {
            let held = now.saturating_duration_since(at).min(HELD_TICK_MAX);
            self.held_total.add(held);
        }
    }

    /// The tick composed and published: remember what it drew.
    pub(super) fn published(
        &mut self,
        key: Option<UnchangedTickKey>,
        now: Instant,
        echo: PublishedEcho,
    ) {
        if !self.enabled {
            return;
        }
        self.last = key.map(|key| (key, now, echo));
        self.last_tick_at = Some(now);
    }

    /// See [`HeldTotal`].
    pub(super) fn held_total(&self) -> Duration {
        self.held_total.get()
    }

    #[cfg(test)]
    pub(super) fn set_held_total_for_test(&mut self, held_total: Duration) {
        self.held_total = HeldTotal::default();
        self.held_total.add(held_total);
    }

    /// A picture is out at `now`. While a scene waits for its new capture
    /// (`waiting`, bounded by `LEG_SCENE_HOLD_MAX`) the app is refused every
    /// picture (`takeable` is false) and stays on the one it has: that wait is
    /// on purpose too.
    pub(super) fn picture_out(&mut self, now: Instant, takeable: bool, waiting: bool) {
        if self.leased && !takeable && waiting {
            self.count_as_held(now);
        }
    }

    /// The tick composed but published nothing (a retained native frame, a
    /// failed compose): never hold on its account.
    pub(super) fn forget(&mut self) {
        self.last = None;
    }

    /// How many ticks held their picture since the run started.
    pub(super) fn held_ticks(&self) -> u64 {
        self.held
    }
}

/// The key, or `None` when the tick may not hold.
pub(super) fn tick_key(
    platform: HoldPlatform,
    eligibility: HoldEligibility,
    motion: TickMotion,
    key: impl FnOnce() -> UnchangedTickKey,
) -> Option<UnchangedTickKey> {
    (eligibility.allows_hold(platform) && !motion.animated()).then(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible() -> HoldEligibility {
        HoldEligibility {
            native_preview_only: true,
            capture_leased: false,
            benchmark: false,
            pixel_demanded: false,
            picture_waiters: false,
            display_demanded: false,
            live_source: false,
        }
    }

    /// The same run with the CPU ring reading it, as GPUI's Windows Preview.
    fn ring_read() -> HoldEligibility {
        HoldEligibility {
            display_demanded: true,
            ..eligible()
        }
    }

    const PLATFORMS: [(HoldPlatform, fn() -> HoldEligibility); 2] = [
        (HoldPlatform::MacOs, eligible),
        (HoldPlatform::Windows, ring_read),
    ];

    fn echo() -> PublishedEcho {
        PublishedEcho {
            compositor_backend: CompositorBackend::Metal,
            compositor_fallback_reason: None,
            metal_target_handoff: None,
            program_leg_published: false,
            program_leg_source: ProgramLegSource::Off,
        }
    }

    fn key(revision: u64) -> UnchangedTickKey {
        UnchangedTickKey {
            canvas: (1920, 1080),
            snapshot: Some(CompositorSceneSnapshot {
                selected_sources: None,
                revision,
                scene: None,
                layout: crate::protocol::default_layout_settings(),
                active_screen: None,
                synthetic_hard_content: false,
            }),
            camera: None,
            other_cameras: Vec::new(),
            screen: None,
            active_image: None,
            background_image: None,
            overlays: Vec::new(),
            banners: Vec::new(),
            program_leg_planned: false,
            presenting: true,
            display_opens: 1,
            screen_privacy: (false, 0),
        }
    }

    fn enabled() -> UnchangedTicks {
        UnchangedTicks {
            enabled: true,
            ..UnchangedTicks::default()
        }
    }

    #[test]
    fn an_unchanged_picture_holds_until_the_heartbeat() {
        let mut ticks = enabled();
        let t0 = Instant::now();
        assert!(
            ticks.hold(Some(&key(1)), t0).is_none(),
            "nothing published yet"
        );
        ticks.published(Some(key(1)), t0, echo());
        let frame = Duration::from_millis(33);
        for n in 1..30 {
            assert!(
                ticks.hold(Some(&key(1)), t0 + frame * n).is_some(),
                "tick {n} holds"
            );
        }
        assert!(
            ticks
                .hold(Some(&key(1)), t0 + UNCHANGED_HEARTBEAT)
                .is_none(),
            "the heartbeat composes"
        );
        assert_eq!(ticks.held_ticks(), 29);
    }

    #[test]
    fn a_changed_input_composes_at_once() {
        let mut ticks = enabled();
        let t0 = Instant::now();
        ticks.published(Some(key(1)), t0, echo());
        assert!(
            ticks.hold(Some(&key(2)), t0).is_none(),
            "a new scene revision"
        );

        let mut moved = key(1);
        moved.screen = Some(SourceFrameIdentity {
            sequence: 9,
            captured_at: t0,
            stale: false,
        });
        assert!(ticks.hold(Some(&moved), t0).is_none(), "a new screen frame");

        let mut stale = moved.clone();
        ticks.published(Some(moved.clone()), t0, echo());
        assert!(ticks.hold(Some(&moved), t0).is_some());
        stale.screen.as_mut().unwrap().stale = true;
        assert!(ticks.hold(Some(&stale), t0).is_none(), "a frame gone stale");

        let mut resized = key(1);
        resized.canvas = (1280, 720);
        assert!(ticks.hold(Some(&resized), t0).is_none(), "a new canvas");

        let mut reopened = key(1);
        ticks.published(Some(key(1)), t0, echo());
        reopened.display_opens += 1;
        assert!(ticks.hold(Some(&reopened), t0).is_none(), "a new reader");

        // Hide, then Show: each edge is a change of its own.
        let mut hidden = key(1);
        hidden.screen_privacy = (true, 1);
        assert!(ticks.hold(Some(&hidden), t0).is_none(), "Hide screen");
        ticks.published(Some(hidden), t0, echo());
        let mut shown = key(1);
        shown.screen_privacy = (false, 1);
        assert!(ticks.hold(Some(&shown), t0).is_none(), "Show screen");
    }

    #[test]
    fn a_tick_that_published_nothing_never_holds_the_picture_before_it() {
        let mut ticks = enabled();
        let t0 = Instant::now();
        ticks.published(Some(key(1)), t0, echo());
        ticks.forget();
        assert!(ticks.hold(Some(&key(1)), t0).is_none());
    }

    #[test]
    fn an_overlay_is_judged_by_its_pixels_not_its_revision() {
        let overlay = |pixels: Arc<Vec<u8>>| CaptionOverlay {
            rgba: Arc::clone(&pixels),
            bgra: pixels,
            width: 2,
            height: 1,
            placement: OverlayPlacement::from(crate::captions::CaptionOverlayPosition::Bottom),
            revision: 1,
        };
        let first = overlay(Arc::new(vec![1; 8]));
        let same = first.clone();
        // A new caption line: new pixels, same style revision.
        let next = overlay(Arc::new(vec![1; 8]));
        assert_eq!(
            OverlayIdentity::of("caption", &first),
            OverlayIdentity::of("caption", &same)
        );
        assert_ne!(
            OverlayIdentity::of("caption", &first),
            OverlayIdentity::of("caption", &next)
        );
        assert_ne!(
            OverlayIdentity::of("caption", &first),
            OverlayIdentity::of("chat", &same),
            "the same raster in another slot draws elsewhere"
        );
    }

    #[test]
    fn an_animated_layer_or_a_cadence_reader_never_holds() {
        let motions = [
            TickMotion {
                live_background: true,
                ..TickMotion::default()
            },
            TickMotion {
                transition_in_flight: true,
                ..TickMotion::default()
            },
            TickMotion {
                editor_draft: true,
                ..TickMotion::default()
            },
            TickMotion {
                buddy: true,
                ..TickMotion::default()
            },
            TickMotion {
                test_pattern: true,
                ..TickMotion::default()
            },
            TickMotion {
                leg_waiting_on_capture: true,
                ..TickMotion::default()
            },
        ];
        for (platform, eligible) in PLATFORMS {
            for motion in motions {
                assert!(
                    tick_key(platform, eligible(), motion, || key(1)).is_none(),
                    "{platform:?} {motion:?}"
                );
            }
            let readers = [
                HoldEligibility {
                    native_preview_only: false,
                    ..eligible()
                },
                HoldEligibility {
                    capture_leased: true,
                    ..eligible()
                },
                HoldEligibility {
                    benchmark: true,
                    ..eligible()
                },
                HoldEligibility {
                    pixel_demanded: true,
                    ..eligible()
                },
                HoldEligibility {
                    picture_waiters: true,
                    ..eligible()
                },
            ];
            for reader in readers {
                assert!(
                    tick_key(platform, reader, TickMotion::default(), || key(1)).is_none(),
                    "{platform:?} {reader:?}"
                );
            }
            assert!(
                tick_key(platform, eligible(), TickMotion::default(), || key(1)).is_some(),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn each_platform_holds_only_for_its_own_preview_route() {
        let live = |eligibility| HoldEligibility {
            live_source: true,
            ..eligibility
        };
        // macOS draws the native layer: a CPU ring reads every frame there,
        // as before plan 272, and a still camera or screen may hold.
        assert!(!ring_read().allows_hold(HoldPlatform::MacOs));
        assert!(live(eligible()).allows_hold(HoldPlatform::MacOs));
        // Windows holds for the ring only (Electron's proof surface draws
        // from metadata frames), and never with a live source in the scene.
        assert!(!eligible().allows_hold(HoldPlatform::Windows));
        assert!(!live(ring_read()).allows_hold(HoldPlatform::Windows));
        for eligibility in [eligible(), ring_read()] {
            assert!(!eligibility.allows_hold(HoldPlatform::Unmeasured));
        }
    }

    #[test]
    fn an_animated_tick_forgets_the_last_picture() {
        let mut ticks = enabled();
        let t0 = Instant::now();
        ticks.published(Some(key(1)), t0, echo());
        assert!(ticks.hold(None, t0).is_none());
        assert!(
            ticks.hold(Some(&key(1)), t0).is_none(),
            "the animation's last frame is not the static picture"
        );
    }

    #[test]
    fn a_disabled_run_composes_every_tick() {
        let mut ticks = UnchangedTicks::default();
        let t0 = Instant::now();
        ticks.published(Some(key(1)), t0, echo());
        assert!(ticks.hold(Some(&key(1)), t0).is_none());
    }

    /// The time the presenter may take off its gap: the held second of a still
    /// picture, but not the compositor's own stall.
    #[test]
    fn held_total_counts_the_held_ticks_but_no_stall() {
        let frame = Duration::from_millis(33);
        let t0 = Instant::now();
        let mut ticks = UnchangedTicks::enabled_for_test();
        ticks.published(Some(key(1)), t0, echo());
        for n in 1..=30 {
            assert!(ticks.hold(Some(&key(1)), t0 + frame * n).is_some());
        }
        assert_eq!(ticks.held_total().as_millis(), 990);

        // The compositor stalls for half a second between two held ticks.
        let mut ticks = UnchangedTicks::enabled_for_test();
        ticks.published(Some(key(1)), t0, echo());
        let late = t0 + Duration::from_millis(500);
        assert!(ticks.hold(Some(&key(1)), late).is_some());
        assert_eq!(ticks.held_total(), HELD_TICK_MAX);
    }

    /// No picture clears the held time, shown or not. The ones the app is
    /// refused while a new capture starts add their own.
    #[test]
    fn no_picture_clears_the_held_time_and_a_refused_one_adds_its_wait() {
        let frame = Duration::from_millis(33);
        let t0 = Instant::now();
        let held_after = |leased, waiting| {
            let mut ticks = UnchangedTicks {
                leased,
                ..UnchangedTicks::enabled_for_test()
            };
            ticks.published(Some(key(1)), t0, echo());
            for n in 1..=10 {
                assert!(ticks.hold(Some(&key(1)), t0 + frame * n).is_some());
            }
            for n in 11..=15 {
                ticks.picture_out(t0 + frame * n, false, waiting);
                ticks.published(None, t0 + frame * n, echo());
            }
            let held_total = ticks.held_total();
            ticks.picture_out(t0 + frame * 16, true, false);
            assert_eq!(ticks.held_total(), held_total);
            held_total.as_millis()
        };
        assert_eq!(held_after(true, true), 495);
        // A commit crossed one picture: the wait for the next is no hold.
        assert_eq!(held_after(true, false), 330);
        // Without a lease the app is refused no picture.
        assert_eq!(held_after(false, true), 330);
    }

    /// A run ends while it holds a picture, and the next one starts: what the
    /// app was shown since is one gap, and the total covers all of it.
    #[test]
    fn a_new_run_goes_on_with_the_held_total() {
        let frame = Duration::from_millis(33);
        let mut at = Instant::now();
        let total = HeldTotal::default();
        for run in 1..=3 {
            let mut ticks = UnchangedTicks {
                enabled: true,
                ..UnchangedTicks::for_run(total.clone())
            };
            ticks.published(Some(key(1)), at, echo());
            for _ in 0..10 {
                at += frame;
                assert!(ticks.hold(Some(&key(1)), at).is_some());
            }
            assert_eq!(ticks.held_total().as_millis(), 330 * run);
        }
        assert_eq!(total.get().as_millis(), 990);
    }
}

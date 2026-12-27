//! Who draws the program on Linux: the graphics chip, or the processor while
//! the chip is not to be trusted.
//!
//! The chip has to prove itself first: a worker draws practice pictures beside
//! the processor, which are never published, and takes over after three good
//! ones in a row, or two seconds of good ones once it was seen to be slow.
//! Nothing here waits on the drawing thread unless the chip is the one drawing.
//!
//! A chip that answers far too slowly once, or slowly three times in a second,
//! is left at once, as a recording cannot wait for it, and the processor draws
//! until the run ends. Trying it again after a pause is written and tested
//! here, but switched off, see [`LinuxGlCompositorSlot::comes_back`].
//!
//! A chip that is ready only inside a recording stays out of it, unless the
//! processor cannot do without it: see [`Moment`].
//!
//! When a green screen is switched on while the processor draws, the last
//! picture stays for a moment instead of a slow one of the processor's: see
//! [`LinuxGlCompositorSlot::begin_hold`]. Hide screen always ends that.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::{
    ChromeQuad, CompositorRenderInputs, FrameHandle, PreviewCameraPixelFormat,
    PreviewScreenPixelFormat, SourceKey, linux_scene_layers, raw_yuv420p_len,
    source_frame_is_too_stale,
};
use crate::linux_gl_compositor::{
    COMMAND_TIMEOUT, ChipLimit, ChipLoss, GpuChromaKey, GpuCompositeOutput, GpuCompositeRequest,
    GpuFallbackReason, GpuLayer, GpuLayerMask, LinuxGlCompositor, OpenFailure, PRACTICE_LIMIT,
    PRACTICE_SLOW, PracticeNews, PracticeOutcome, releases,
};
use crate::screen_privacy::ScreenPrivacyView;

/// Good practice pictures in a row before the chip draws the program.
const GOOD_PRACTICES: u32 = 3;
/// A whole round: one picture to wake the chip, and the good ones. The worker
/// draws it in one go. One picture a tick is as slow as the processor, and a
/// recording that starts waits for that: a green screen takes it 100 ms and
/// more.
const ROUND: u32 = 1 + GOOD_PRACTICES;
/// Three quick pictures are 50 ms at most. A chip another program keeps busy
/// has such a gap now and then, and the next picture is late again: a
/// recording stood still for a third of a second (26 Dec 2026). So a chip that
/// was slow has to be quick for this long, looked at this often.
const PROOF: Duration = Duration::from_secs(2);
const PROOF_EVERY: Duration = Duration::from_millis(200);
/// A picture this late is seen as one that stands still.
const STANDS_STILL: Duration = Duration::from_millis(100);
/// The chip answers well, but the processor is quicker for this scene (one
/// camera in 4K is only copied): how long until the next practice pictures.
const OUTDONE_FOR: Duration = Duration::from_secs(10);
/// How long a run that starts with a green screen may show nothing yet, see
/// [`LinuxGlCompositorSlot::meanwhile`]: while nothing is heard of the chip,
/// and once its first practice picture is there. The processor's picture that
/// would begin instead takes longer than the rest of the round.
const FIRST_WORD: Duration = Duration::from_millis(200);
const FIRST_ROUND: Duration = Duration::from_millis(400);
/// What the processor takes for a green screen, as long as it has not drawn
/// one: less than it does on nearly every computer.
const GREEN_SCREEN: Duration = Duration::from_millis(100);
/// Shown pictures in a row that took the chip longer than a frame lasts,
/// before another scene is a reason to compare it with the processor again.
const SLOW_PICTURES: u32 = 3;
/// A chip that others keep busy is left before a recording shows it: when one
/// picture has to wait this long for it, or at the third one within a second
/// that waited longer than two frames last. A chip that needs 100 ms for every
/// picture stayed under all other limits: ten pictures a second, for as long
/// as the other program ran (26 Dec 2026). See [`Patience`].
const MAY_WAIT: Duration = Duration::from_millis(150);
const LATE_WITHIN: Duration = Duration::from_secs(1);
/// The pauses after one loss, a second, and so on, if the chip comes back.
const PAUSES: [Duration; 6] = [
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(40),
    Duration::from_secs(80),
    Duration::from_secs(160),
    Duration::from_secs(300),
];
/// How long a worker may have nothing to practise on. One that has drawn then
/// forgets its pictures. One that has not is closed: until its first picture
/// the probe sentinel is armed, and an engine that is killed then locks the
/// chip out.
const IDLE_FOR: Duration = Duration::from_secs(1);
/// This long without a loss, and the next pause is the first one again.
const GOOD_FOR: Duration = Duration::from_secs(300);

/// How long a run that feeds an encoder may bring the chip in for a plain
/// scene. A free, warm chip needs 33 ms in 1080p, a cold one or 4K more. Beside
/// a program that keeps it busy it was ready after 0.5 to 12.5 s, inside the
/// recording, and lost again every time (7 of 12 takes, 26 Dec 2026).
const FIRST_MOMENT: Duration = Duration::from_millis(200);
/// Pictures in a row the processor needed longer for than a frame lasts,
/// before the chip is asked all the same.
const SLOW_PROCESSOR: u32 = 3;

/// How long the last picture may stay when a green screen is switched on. The
/// processor's first ones take 106 to 151 ms each, and the chip was only used
/// after 279 to 371 ms, as the drawing thread was busy with them (4K 60,
/// 26 Dec 2026).
const HOLD: Duration = Duration::from_millis(150);
/// One practice picture this quick ends the hold on the chip, also one that
/// wakes it. A free chip needs 72 to 78 ms for it.
const HOLD_PROOF: Duration = Duration::from_millis(100);
/// A picture without a green screen this quick says that the chip is well.
const ANSWERS_WELL: Duration = Duration::from_millis(50);

/// The worker as the slot uses it; tests put a fake in its place.
pub(super) trait ChipWorker: Sized + Send + 'static {
    fn max_texture_size(&self) -> u32;
    /// Waits for the picture, up to the worker's own limits.
    fn composite(
        &mut self,
        request: GpuCompositeRequest,
    ) -> Result<GpuCompositeOutput, (GpuFallbackReason, Option<Vec<u8>>)>;
    fn take_loss(&mut self) -> ChipLoss;
    /// Waits for the worker to end, half a second at most.
    fn close(self);
    // None of these ever waits.
    fn practise(&mut self, scene: GpuCompositeRequest, pictures: u32) -> bool;
    fn practice_news(&mut self) -> PracticeNews;
    fn forget_sources(&mut self) -> bool;
    fn abandon(self);
}

impl ChipWorker for LinuxGlCompositor {
    fn max_texture_size(&self) -> u32 {
        self.max_texture_size()
    }
    fn composite(
        &mut self,
        request: GpuCompositeRequest,
    ) -> Result<GpuCompositeOutput, (GpuFallbackReason, Option<Vec<u8>>)> {
        self.composite(request)
    }
    fn take_loss(&mut self) -> ChipLoss {
        self.take_loss()
    }
    fn close(self) {
        drop(self);
    }
    fn practise(&mut self, scene: GpuCompositeRequest, pictures: u32) -> bool {
        self.practise(scene, pictures)
    }
    fn practice_news(&mut self) -> PracticeNews {
        self.practice_news()
    }
    fn forget_sources(&mut self) -> bool {
        self.forget_sources()
    }
    fn abandon(self) {
        self.abandon();
    }
}

type Opened<W> = mpsc::Receiver<Result<W, OpenFailure>>;
/// Opens a worker aside and has it practise on the scene that many times.
type Open<W> = dyn Fn(GpuCompositeRequest, u32) -> Opened<W> + Send + Sync;

/// A worker on its way, with the scene of its first round.
struct Opening<W> {
    opened: Opened<W>,
    /// The tick that asked for it.
    asked_at: Instant,
    scene: SceneShape,
    drawing: Drawing,
    processor_took: ProcessorTook,
    /// A source went, or Hide screen came or went: the round is of no use.
    stale: bool,
}

fn log_held_in_vain(now: Instant, since: Instant) {
    tracing::info!(
        held_ms = now.saturating_duration_since(since).as_millis() as u64,
        "Linux compositor kept the last picture, but the graphics chip was too slow"
    );
}

/// What makes one scene cost more than another: the canvas, and each layer's
/// source, size and green screen. Not where a layer is, which moves.
type SceneShape = ((u32, u32), Vec<(u64, u32, u32, Option<[u32; 11]>)>);

fn scene_shape(canvas: (u32, u32), layers: &[GpuLayer]) -> SceneShape {
    let layer = |layer: &GpuLayer| {
        let source = &layer.source;
        let keyed = layer.chroma_key.as_ref().map(GpuChromaKey::key_bits);
        (source.source_key, source.width, source.height, keyed)
    };
    (canvas, layers.iter().map(layer).collect())
}

fn is_keyed((_, layers): &SceneShape) -> bool {
    layers.iter().any(|(.., keyed)| keyed.is_some())
}

/// How the processor has to draw the layers of a scene: a camera it only copies
/// takes it a fraction of one that is resized or has changed colours.
type Drawing = Vec<LayerDrawing>;

#[derive(Debug, PartialEq, Eq)]
struct LayerDrawing {
    size: [i32; 2],
    copied: bool,
    resized: bool,
    mirrored: bool,
    masked: bool,
    coloured: bool,
}

fn drawing(layers: &[GpuLayer]) -> Drawing {
    let layer = |layer: &GpuLayer| LayerDrawing {
        size: [layer.dest_rect[2], layer.dest_rect[3]],
        copied: layer.copied,
        resized: layer.bilinear,
        mirrored: layer.mirror_x,
        masked: !matches!(layer.mask, GpuLayerMask::None),
        coloured: layer.camera_look.is_some(),
    };
    layers.iter().map(layer).collect()
}

/// What is seen where, whatever green is cut out of it.
type Framing = Vec<LayerFraming>;

#[derive(Debug, PartialEq)]
struct LayerFraming {
    source: (u64, u32, u32),
    dest: [i32; 4],
    crop: [f64; 4],
    mirrored: bool,
    masked: bool,
    coloured: bool,
}

fn framing(layers: &[GpuLayer]) -> Framing {
    let layer = |layer: &GpuLayer| LayerFraming {
        source: (
            layer.source.source_key,
            layer.source.width,
            layer.source.height,
        ),
        dest: layer.dest_rect,
        crop: layer.src_pixel_rect,
        mirrored: layer.mirror_x,
        masked: !matches!(layer.mask, GpuLayerMask::None),
        coloured: layer.camera_look.is_some(),
    };
    layers.iter().map(layer).collect()
}

fn has_green_screen(layers: &[GpuLayer]) -> bool {
    layers.iter().any(|layer| layer.chroma_key.is_some())
}

/// What the processor takes for the scene of a round.
#[derive(Clone, Copy, Debug)]
struct ProcessorTook {
    time: Duration,
    /// It has not drawn that scene yet. A practice picture that is slower than
    /// this then says nothing, for or against the chip.
    assumed: bool,
}

impl ProcessorTook {
    fn unknown(layers: &[GpuLayer]) -> Self {
        let assumed = has_green_screen(layers);
        let time = if assumed {
            GREEN_SCREEN
        } else {
            Duration::ZERO
        };
        Self { time, assumed }
    }

    fn measured(time: Duration) -> Self {
        Self {
            time,
            assumed: false,
        }
    }
}

impl<W> Warming<W> {
    fn new(worker: W, now: Instant) -> Self {
        Self {
            worker,
            in_flight: None,
            stale: false,
            processor_took: ProcessorTook::measured(Duration::ZERO),
            scene: SceneShape::default(),
            drawing: Drawing::default(),
            scene_at: None,
            awake: false,
            answers_well: false,
            quick: false,
            good: 0,
            good_since: None,
            good_until: None,
            doubted: false,
            outdone_pictures: 0,
            outdone: None,
            proven: false,
            since: now,
            drawn: 0,
            slowest: Duration::ZERO,
            idle_since: now,
            spent: Duration::ZERO,
            owes_clear: false,
        }
    }

    fn good_one(&mut self, now: Instant) {
        self.good += 1;
        self.good_since.get_or_insert(now);
        self.good_until = Some(now);
    }

    fn start_over(&mut self) {
        self.good = 0;
        self.good_since = None;
        self.good_until = None;
    }

    /// Whether the chip may draw what is shown. One that was slow has to show
    /// more, unless the processor is known not to keep up with this scene
    /// either. Time counts only up to the last good picture: nothing is known
    /// of the chip since.
    fn is_trusted(&self, frame: Duration) -> bool {
        let quick_for = self
            .good_since
            .zip(self.good_until)
            .map_or(Duration::ZERO, |(since, until)| until - since);
        let processor_too_slow = !self.processor_took.assumed && self.processor_took.time > frame;
        self.good >= GOOD_PRACTICES
            && self.in_flight.is_none()
            && (!self.doubted || quick_for >= PROOF || processor_too_slow)
    }

    /// The end of a practice round. Nothing of a camera or screen stays in a
    /// worker that is not drawing.
    fn end_round(&mut self) {
        self.awake = false;
        self.start_over();
        self.outdone_pictures = 0;
        self.spent = Duration::ZERO;
        self.owes_clear = true;
    }
}

/// When to leave a chip that is late, for the scene drawn now: only if the
/// processor is seen to keep up with that scene. To see it, the processor
/// draws the picture after a late one, so a chip that is in time never makes
/// room for it. Where the processor is slow that picture is a stop of its own:
/// one, and the next one no sooner than [`OUTDONE_FOR`] later.
#[derive(Default)]
struct Patience {
    /// The rest holds for this one.
    drawing: Drawing,
    /// What the processor took when it last drew this scene, if that is known.
    processor_took: Option<Duration>,
    /// When the last two late pictures were shown, the older one first.
    late: [Option<Instant>; 2],
    /// The processor is to draw the next picture.
    processor_next: bool,
    /// The tick of the last picture it drew for that.
    processor_at: Option<Instant>,
    /// It does not keep up either: until then nothing is held against the chip.
    patient_until: Option<Instant>,
}

impl Patience {
    fn may_wait(&self, frame: Duration) -> Duration {
        match self.processor_took {
            Some(took) if took <= frame => MAY_WAIT,
            _ => COMMAND_TIMEOUT,
        }
    }

    /// The chip was waited for that long, and its picture is shown. Whether
    /// that was the last one.
    fn ends_after(&mut self, now: Instant, waited: Duration, frame: Duration) -> bool {
        if waited <= frame * 2 || self.patient_until.is_some_and(|until| now < until) {
            return false;
        }
        if self.processor_took.is_some_and(|took| took > frame) {
            // Then it is seen anew: one slow picture can be anybody's fault.
            *self = Self {
                drawing: std::mem::take(&mut self.drawing),
                patient_until: Some(now + OUTDONE_FOR),
                ..Self::default()
            };
            return false;
        }
        let [older, newer] = self.late;
        if self.processor_took.is_some()
            && older.is_some_and(|at| now.saturating_duration_since(at) <= LATE_WITHIN)
        {
            return true;
        }
        self.late = [newer, Some(now)];
        self.processor_next = true;
        false
    }

    /// Whether the picture of this tick is the processor's.
    fn is_the_processors(&mut self, now: Instant) -> bool {
        let its = std::mem::take(&mut self.processor_next);
        if its {
            self.processor_at = Some(now);
        }
        its
    }

    fn processor_drew(&mut self, now: Instant, took: Duration) {
        if self.processor_at == Some(now) {
            self.processor_took = Some(took);
        }
    }
}

/// When a run that feeds an encoder still lets the chip take over: for
/// [`FIRST_MOMENT`] from the tick that first asked it or first drew for the
/// encoder, whichever came first. So a session that takes over a Preview keeps
/// the chip if it draws there, and goes without if it was asked long ago and is
/// still not ready. A Preview that never drew says nothing about the chip.
#[derive(Default)]
struct Moment {
    feeds_an_encoder: bool,
    since: Option<Instant>,
    /// Neither asked nor feeding an encoder since then. After [`IDLE_FOR`] of
    /// such ticks the next one begins anew. A run that stands still has no
    /// ticks at all, and begins nothing.
    rests_since: Option<Instant>,
    /// The log has the end of it.
    told: bool,
}

impl Moment {
    /// Every tick, drawn or not.
    fn tick(&mut self, now: Instant, feeds_an_encoder: bool) {
        self.feeds_an_encoder = feeds_an_encoder;
        if feeds_an_encoder {
            self.draws(now);
        } else if now.saturating_duration_since(*self.rests_since.get_or_insert(now)) >= IDLE_FOR {
            *self = Self::default();
        }
    }

    /// This tick asks the chip, or draws for an encoder.
    fn draws(&mut self, now: Instant) {
        self.since.get_or_insert(now);
        self.rests_since = None;
    }

    fn is_over(&self, now: Instant) -> bool {
        self.feeds_an_encoder
            && self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) >= FIRST_MOMENT)
    }
}

/// The processor is quicker for this scene. No loss: the chip is well.
struct Outdone {
    until: Instant,
    scene: SceneShape,
    /// The processor needed less than half a frame. Once it does not, the
    /// chip is asked again at once.
    processor_in_time: bool,
}

/// A worker nobody sees a picture of yet.
struct Warming<W> {
    worker: W,
    /// The worker has practice pictures to draw, and since when.
    in_flight: Option<Instant>,
    /// Those were asked for before a clearing: how they went no longer counts.
    stale: bool,
    processor_took: ProcessorTook,
    /// The scene of the last practice picture.
    scene: SceneShape,
    drawing: Drawing,
    /// The last tick with a scene the chip could draw.
    scene_at: Option<Instant>,
    /// The first picture of a round only wakes the chip: after a rest it can
    /// be slow for a reason that says nothing about the scene.
    awake: bool,
    /// Its last practice picture without a green screen was quick.
    answers_well: bool,
    /// The last one it was asked for was quick enough for a hold.
    quick: bool,
    good: u32,
    /// When the first and the last of those good ones were seen.
    good_since: Option<Instant>,
    good_until: Option<Instant>,
    /// It was lost, or a practice picture would have stood still.
    doubted: bool,
    /// Practice pictures of this round that were quick, but not good. Good
    /// ones in between do not take them back, or a chip that is now a little
    /// quicker and now a little slower would practise for ever.
    outdone_pictures: u32,
    outdone: Option<Outdone>,
    /// It has drawn a picture, however long that took.
    proven: bool,
    /// For the log: since when, how many it drew, and the slowest one.
    since: Instant,
    drawn: u32,
    slowest: Duration,
    /// When it was last without a practice picture to draw.
    idle_since: Instant,
    /// Spent on slow practice pictures of this round.
    spent: Duration,
    /// The worker still has to be told to forget its pictures.
    owes_clear: bool,
}

enum ChipState<W> {
    /// Nothing the chip could draw has come yet.
    Unopened,
    Opening(Opening<W>),
    Warming(Warming<W>),
    On {
        worker: W,
        since: Instant,
        pictures: u64,
        /// The scene it draws, and how many pictures of it in a row were slow.
        scene: SceneShape,
        slow: u32,
        patience: Patience,
        owes_clear: bool,
    },
    /// Lost. Tried again then, if it comes back at all.
    Resting {
        until: Instant,
    },
    /// Never tried again.
    Off(GpuFallbackReason),
}

impl<W> ChipState<W> {
    fn name(&self) -> &'static str {
        match self {
            Self::Unopened => "unopened",
            Self::Opening(_) => "opening",
            Self::Warming(_) => "warming",
            Self::On { .. } => "on",
            Self::Resting { .. } => "resting",
            Self::Off(_) => "off",
        }
    }
}

/// The loss the chip has not come back from.
#[derive(Clone, Copy, Debug)]
struct Lost {
    at: Instant,
    message: &'static str,
    tries: u32,
}

/// The last picture that was really drawn, by the chip or the processor.
#[derive(Clone, Copy, Debug)]
struct Shown {
    privacy_generation: u64,
    /// It was one of [`LinuxGlCompositorSlot::scene`], not one with something
    /// on top that the chip cannot draw.
    of_the_scene: bool,
}

/// Owned by the render loop. Observe device and visibility edges even on ticks
/// that only publish metadata or draw a scene the GL worker cannot handle.
pub(super) struct LinuxGlCompositorSlot<W: ChipWorker = LinuxGlCompositor> {
    state: ChipState<W>,
    open: Arc<Open<W>>,
    /// When this run asked for its first worker, and whether it has shown a
    /// picture since it began.
    first_asked_at: Option<Instant>,
    begun: bool,
    lost: Option<Lost>,
    /// Losses since the chip last did well for [`GOOD_FOR`].
    losses: usize,
    /// Whether a lost chip is tried again after a pause. Off in the app: while
    /// another program filled the chip in waves, a recording stood still more
    /// often with it than without (26 Dec 2026). Only the tests turn it on.
    comes_back: bool,
    /// The scene the worker turned down. Like one the chip cannot draw, it is
    /// neither practised on nor a reason to open a worker.
    rejected: Option<SceneShape>,
    /// Half a frame interval, from the last tick that had a scene to draw.
    good_under: Duration,
    moment: Moment,
    /// The chip may not take over the scene of the last such tick: neither
    /// opened nor practised on, or a worker would be opened and closed for ever.
    too_late: bool,
    /// The last tick with a scene the chip could draw, and that scene.
    asked_at: Option<Instant>,
    scene: SceneShape,
    framing: Framing,
    /// The picture of the last tick, `None` if that tick drew none.
    shown: Option<Shown>,
    /// This tick drew one.
    drew: bool,
    /// The last picture stays since then, see [`Self::begin_hold`].
    hold: Option<Instant>,
    /// The scene of the last hold: it gets no second one.
    held: Option<SceneShape>,
    /// How many pictures of it in a row were slow on the processor. Enough of
    /// them, or a chip in use that is only compared, and the moment does not
    /// matter until the chip is in or was found to be no better.
    slow_processor: u32,
    needs_the_chip: bool,
    devices: [Option<SourceKey>; 2],
    present: [bool; 2],
    privacy: (bool, u64),
    privacy_generation: u64,
    /// [`releases`] when the last worker was asked for.
    releases: u64,
}

impl Default for LinuxGlCompositorSlot {
    fn default() -> Self {
        Self::opening_with(Arc::new(LinuxGlCompositor::open_aside))
    }
}

impl<W: ChipWorker> std::fmt::Debug for LinuxGlCompositorSlot<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxGlCompositorSlot")
            .field("state", &self.state.name())
            .field("off", &self.off_reason())
            .field("lost", &self.lost)
            .field("losses", &self.losses)
            .field("privacy_generation", &self.privacy_generation)
            .finish_non_exhaustive()
    }
}

impl<W: ChipWorker> Drop for LinuxGlCompositorSlot<W> {
    /// The end of a run waits a moment for a worker that draws, as ever, and
    /// for no other: the next run may be waiting to start. What the end of the
    /// engine has to wait for is `leave_no_probe_behind`'s.
    fn drop(&mut self) {
        match std::mem::replace(&mut self.state, ChipState::Unopened) {
            ChipState::On { worker, .. } => worker.close(),
            ChipState::Warming(warming) => warming.worker.abandon(),
            // One that comes later is closed by the thread that opened it.
            ChipState::Opening(opening) => {
                if let Ok(Ok(worker)) = opening.opened.try_recv() {
                    worker.abandon();
                }
            }
            ChipState::Unopened | ChipState::Resting { .. } | ChipState::Off(_) => {}
        }
    }
}

impl<W: ChipWorker> LinuxGlCompositorSlot<W> {
    fn opening_with(open: Arc<Open<W>>) -> Self {
        Self {
            state: ChipState::Unopened,
            open,
            first_asked_at: None,
            begun: false,
            lost: None,
            losses: 0,
            comes_back: false,
            rejected: None,
            good_under: Duration::ZERO,
            moment: Moment::default(),
            too_late: false,
            asked_at: None,
            scene: SceneShape::default(),
            framing: Framing::default(),
            shown: None,
            drew: false,
            hold: None,
            held: None,
            slow_processor: 0,
            needs_the_chip: false,
            devices: [None, None],
            present: [false; 2],
            privacy: (false, 0),
            privacy_generation: 0,
            releases: 0,
        }
    }

    /// Why the chip is never tried again.
    pub(super) fn off_reason(&self) -> Option<GpuFallbackReason> {
        match self.state {
            ChipState::Off(reason) => Some(reason),
            _ => None,
        }
    }

    /// Every tick, drawn or not. A camera or screen that changed or went, and
    /// both edges of Hide screen, clear the pictures the chip holds.
    pub(super) fn observe_sources(
        &mut self,
        now: Instant,
        feeds_an_encoder: bool,
        privacy: ScreenPrivacyView,
        devices: [Option<&SourceKey>; 2],
        screen: Option<&FrameHandle<PreviewScreenPixelFormat>>,
        camera: Option<&FrameHandle<PreviewCameraPixelFormat>>,
    ) {
        let present = [
            screen.is_some(),
            camera.is_some_and(|frame| !source_frame_is_too_stale(frame.captured_at)),
        ];
        let changed = self.devices.each_ref().map(Option::as_ref) != devices;
        let disappeared = self
            .present
            .into_iter()
            .zip(present)
            .any(|(was, now)| was && !now);
        // The still that hides the screen comes from the same device.
        let privacy = (privacy.hidden, privacy.span);
        let hidden_or_shown = self.privacy != privacy;
        self.present = present;
        self.privacy = privacy;
        if changed {
            self.devices = devices.map(Option::<&_>::cloned);
        }
        if changed || disappeared || hidden_or_shown {
            self.privacy_generation = self.privacy_generation.wrapping_add(1);
            self.hold = None;
            self.clear_worker();
        }
        // The user asked for the chip that was locked out.
        if matches!(self.state, ChipState::Off(GpuFallbackReason::Quarantined))
            && self.releases != releases()
        {
            self.state = ChipState::Unopened;
        }
        if !std::mem::take(&mut self.drew) {
            self.shown = None;
        }
        self.moment.tick(now, feeds_an_encoder);
        self.look(now, false);
    }

    /// The new `privacy_generation` alone has the worker clear before its next
    /// picture. It is told as well, in case there is none, and never waited for.
    fn clear_worker(&mut self) {
        match &mut self.state {
            ChipState::On { owes_clear, .. } => *owes_clear = true,
            ChipState::Opening(opening) => opening.stale = true,
            ChipState::Warming(warming) => {
                // Good ones again, all asked for after the clearing.
                warming.start_over();
                warming.quick = false;
                warming.stale = warming.in_flight.is_some();
                warming.owes_clear = true;
            }
            _ => {}
        }
    }

    /// Whether the chip may still take over the scene of this tick. True when
    /// it is the one of the last tick, only that it now has a green screen.
    fn observe_scene(
        &mut self,
        now: Instant,
        scene: SceneShape,
        framing: Framing,
        green_screen: bool,
    ) -> bool {
        self.moment.draws(now);
        self.asked_at = Some(now);
        let had_green_screen = is_keyed(&self.scene);
        let reframed = self.scene.0 != scene.0 || self.framing != framing;
        self.framing = framing;
        if self.scene != scene {
            self.scene = scene;
            self.hold = None;
            self.forget_the_need();
        } else if reframed {
            self.hold = None;
        }
        self.too_late = self.moment.is_over(now) && !green_screen && !self.needs_the_chip;
        if self.too_late && !self.moment.told && !matches!(self.state, ChipState::On { .. }) {
            self.moment.told = true;
            tracing::info!(
                chip = self.state.name(),
                "Linux compositor: the graphics chip was not ready in time; the processor draws"
            );
        }
        green_screen && !had_green_screen && !reframed
    }

    fn forget_the_need(&mut self) {
        self.slow_processor = 0;
        self.needs_the_chip = false;
    }

    /// Take what other threads have ready. Never waits. The chip takes over
    /// only in a tick that `draws`: before, its scene is not known.
    fn look(&mut self, now: Instant, draws: bool) {
        match &mut self.state {
            ChipState::Opening(opening) => match opening.opened.try_recv() {
                Ok(Ok(worker)) => {
                    self.state = ChipState::Warming(Warming {
                        in_flight: Some(now),
                        stale: opening.stale,
                        processor_took: opening.processor_took,
                        scene: std::mem::take(&mut opening.scene),
                        drawing: std::mem::take(&mut opening.drawing),
                        since: opening.asked_at,
                        doubted: self.lost.is_some(),
                        owes_clear: opening.stale,
                        ..Warming::new(worker, now)
                    });
                    // Its round may be through already.
                    self.look(now, draws);
                }
                Ok(Err(OpenFailure::Final(reason))) => {
                    tracing::info!(?reason, "Linux compositor using multicore CPU fallback");
                    self.state = ChipState::Off(reason);
                }
                Ok(Err(OpenFailure::Lost(loss))) => self.lose(now, loss),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.lose(
                        now,
                        ChipLoss::error("the graphics worker could not be opened"),
                    );
                }
            },
            ChipState::On {
                worker, owes_clear, ..
            } => {
                if *owes_clear {
                    *owes_clear = !worker.forget_sources();
                }
            }
            ChipState::Warming(warming) => {
                if warming.owes_clear {
                    warming.owes_clear = !warming.worker.forget_sources();
                }
                let limit = self
                    .good_under
                    .max(warming.processor_took.time)
                    .min(PRACTICE_SLOW);
                let frame = self.good_under * 2;
                while warming.in_flight.is_some() {
                    let answer = match warming.worker.practice_news() {
                        PracticeNews::Waiting => break,
                        PracticeNews::Answer(answer) => answer,
                        PracticeNews::Over => {
                            warming.in_flight = None;
                            warming.stale = false;
                            break;
                        }
                    };
                    let stale = warming.stale;
                    if answer.last {
                        warming.in_flight = None;
                        warming.stale = false;
                    }
                    if matches!(answer.outcome, PracticeOutcome::Drawn) {
                        warming.idle_since = now;
                        warming.proven = true;
                        warming.drawn += 1;
                        warming.slowest = warming.slowest.max(answer.took);
                    }
                    if matches!(answer.outcome, PracticeOutcome::Drawn) && !stale {
                        warming.quick = answer.took <= HOLD_PROOF;
                        if warming.awake && !is_keyed(&warming.scene) {
                            warming.answers_well = answer.took <= ANSWERS_WELL;
                        }
                    }
                    match answer.outcome {
                        PracticeOutcome::Drawn if stale => {}
                        PracticeOutcome::Drawn if !warming.awake => warming.awake = true,
                        PracticeOutcome::Drawn if answer.took <= limit => {
                            warming.good_one(now);
                        }
                        PracticeOutcome::Drawn
                            if warming.processor_took.assumed && answer.took <= PRACTICE_SLOW =>
                        {
                            warming.start_over();
                        }
                        PracticeOutcome::Drawn if answer.took <= PRACTICE_SLOW => {
                            warming.start_over();
                            warming.doubted |= answer.took > STANDS_STILL;
                            warming.outdone_pictures += 1;
                        }
                        PracticeOutcome::Drawn => {
                            warming.start_over();
                            warming.doubted = true;
                            warming.spent += answer.took;
                        }
                        PracticeOutcome::Rejected => {
                            self.rejected = Some(warming.scene.clone());
                        }
                        PracticeOutcome::Lost(loss) => return self.lose(now, loss),
                    }
                }
                // One that never answers is in flight the whole time.
                let waiting = warming
                    .in_flight
                    .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
                let spent = warming.spent + waiting;
                let answered = self.hold.is_some() && warming.in_flight.is_none();
                let ends_the_hold = answered && warming.quick;
                if answered
                    && !warming.quick
                    && let Some(since) = self.hold.take()
                {
                    log_held_in_vain(now, since);
                }
                if spent >= PRACTICE_LIMIT {
                    self.lose(now, ChipLoss::new(ChipLimit::Practice, spent));
                } else if (warming.is_trusted(frame) || ends_the_hold) && !self.too_late {
                    if draws {
                        self.take_over(now);
                    }
                } else if warming.outdone_pictures >= GOOD_PRACTICES {
                    warming.end_round();
                    warming.outdone = Some(Outdone {
                        until: now + OUTDONE_FOR,
                        scene: warming.scene.clone(),
                        processor_in_time: warming.processor_took.time <= self.good_under,
                    });
                    self.forget_the_need();
                    if let Some(lost) = self.lost.take() {
                        tracing::info!(
                            "Linux compositor: the graphics chip answers again after {:.1} s; \
                             the processor is quicker for this scene",
                            now.saturating_duration_since(lost.at).as_secs_f64()
                        );
                    }
                } else if warming.in_flight.is_none()
                    && now.saturating_duration_since(warming.idle_since) >= IDLE_FOR
                {
                    if !warming.proven {
                        self.close_unproven();
                    } else if warming.awake {
                        warming.end_round();
                    }
                }
            }
            _ => {}
        }
    }

    /// Nothing went wrong: the next scene the chip can draw opens a new one.
    fn close_unproven(&mut self) {
        if let ChipState::Warming(warming) = std::mem::replace(&mut self.state, ChipState::Unopened)
        {
            warming.worker.abandon();
        }
        self.forget_the_need();
    }

    fn take_over(&mut self, now: Instant) {
        let ChipState::Warming(warming) = std::mem::replace(&mut self.state, ChipState::Unopened)
        else {
            return;
        };
        self.forget_the_need();
        if let Some(since) = self.hold.take() {
            tracing::info!(
                held_ms = now.saturating_duration_since(since).as_millis() as u64,
                "Linux compositor kept the last picture until the graphics chip was ready"
            );
        }
        match self.lost.take() {
            Some(lost) => tracing::info!(
                "Linux compositor is back on the graphics chip after {:.1} s (try {})",
                now.saturating_duration_since(lost.at).as_secs_f64(),
                lost.tries
            ),
            None => tracing::info!(
                after_ms = now.saturating_duration_since(warming.since).as_millis() as u64,
                practice_pictures = warming.drawn,
                slowest_ms = warming.slowest.as_millis() as u64,
                doubted = warming.doubted,
                processor_ms = warming.processor_took.time.as_millis() as u64,
                processor_assumed = warming.processor_took.assumed,
                "Linux compositor using hardware EGL/GLES"
            ),
        }
        let took = warming.processor_took;
        let seen = !took.assumed && !took.time.is_zero();
        self.state = ChipState::On {
            patience: Patience {
                drawing: warming.drawing,
                processor_took: seen.then_some(took.time),
                ..Patience::default()
            },
            worker: warming.worker,
            since: now,
            pictures: 0,
            scene: warming.scene,
            slow: 0,
            owes_clear: false,
        };
    }

    /// Leave the chip, for this run or for a pause. The worker is let go
    /// without waiting for it.
    fn lose(&mut self, now: Instant, loss: ChipLoss) {
        self.hold = None;
        self.forget_the_need();
        let (pictures, on_for) = match std::mem::replace(&mut self.state, ChipState::Unopened) {
            ChipState::On {
                worker,
                since,
                pictures,
                ..
            } => {
                worker.abandon();
                (pictures, now.saturating_duration_since(since))
            }
            ChipState::Warming(warming) => {
                warming.worker.abandon();
                (0, Duration::ZERO)
            }
            _ => (0, Duration::ZERO),
        };
        if on_for >= GOOD_FOR {
            self.losses = 0;
        }
        let pause = PAUSES[self.losses.min(PAUSES.len() - 1)];
        self.losses += 1;
        let message = match loss.limit {
            ChipLimit::Error => "Linux GLES compositor lost its context",
            _ => "Linux GLES compositor: the graphics chip did not answer in time",
        };
        self.lost.get_or_insert(Lost {
            at: now,
            message,
            tries: 0,
        });
        self.state = ChipState::Resting { until: now + pause };
        tracing::warn!(
            limit = loss.limit.label(),
            waited_ms = loss.waited.as_millis() as u64,
            pictures,
            on_for_s = on_for.as_millis() as f64 / 1000.0,
            next_try_s = self.comes_back.then_some(pause.as_secs()),
            detail = loss.detail.as_deref().unwrap_or("none"),
            "Linux compositor left the graphics chip"
        );
    }

    /// The processor draws this picture. That is a fallback only once the
    /// chip was lost; before, it is how every run starts.
    fn processor(&self) -> LinuxGlComposeOutcome {
        self.lost.map_or(LinuxGlComposeOutcome::UseCpu, |lost| {
            LinuxGlComposeOutcome::Fallback(lost.message)
        })
    }

    /// How long the processor took for the scene of the tick at `now`, drawing
    /// only. It is what a practice picture of that tick is measured against.
    pub(super) fn processor_drew(&mut self, now: Instant, took: Duration) {
        self.begun = true;
        self.drew = true;
        self.hold = None;
        self.shown = Some(Shown {
            privacy_generation: self.privacy_generation,
            of_the_scene: self.asked_at == Some(now),
        });
        if self.asked_at == Some(now) {
            self.slow_processor = match took > self.good_under * 2 {
                true => self.slow_processor + 1,
                false => 0,
            };
            // Before the moment is over the chip may come in anyway, and a slow
            // start says nothing about the pictures after it.
            self.needs_the_chip |= self.too_late && self.slow_processor >= SLOW_PROCESSOR;
        }
        let warming = match &mut self.state {
            ChipState::Opening(opening) => {
                if opening.asked_at == now || opening.processor_took.assumed {
                    opening.processor_took = ProcessorTook::measured(took);
                }
                return;
            }
            ChipState::Warming(warming) => warming,
            ChipState::On { patience, .. } => {
                patience.processor_drew(now, took);
                return;
            }
            _ => return,
        };
        if warming.scene_at != Some(now) {
            return;
        }
        if warming.in_flight == Some(now) || warming.processor_took.assumed {
            warming.processor_took = ProcessorTook::measured(took);
        }
        if took > self.good_under
            && warming
                .outdone
                .as_ref()
                .is_some_and(|outdone| outdone.processor_in_time)
        {
            warming.outdone = None;
        }
    }

    /// What a tick shows that the chip does not draw. That is the processor's
    /// picture, but for a run that starts with a green screen: one of those
    /// takes the processor longer than the chip needs to open and to practise,
    /// and a recording that starts would wait for it. So for a moment such a
    /// run shows nothing yet. No tick waits: each one looks at the screen, the
    /// camera and Hide screen anew.
    ///
    /// The same goes for a green screen that is switched on, for the time of
    /// [`Self::begin_hold`].
    fn meanwhile(&mut self, now: Instant, green_screen: bool) -> LinuxGlComposeOutcome {
        let on_its_way = match &self.state {
            ChipState::Opening(opening) => !opening.stale,
            // A doubted one takes longer than a start can wait.
            ChipState::Warming(warming) => {
                warming.in_flight.is_some() && !warming.stale && !warming.doubted
            }
            _ => false,
        };
        if let Some(since) = self.hold {
            if on_its_way && now.saturating_duration_since(since) < HOLD {
                return LinuxGlComposeOutcome::Held;
            }
            self.hold = None;
            log_held_in_vain(now, since);
        }
        let limit = match &self.state {
            ChipState::Warming(warming) if warming.drawn > 0 => FIRST_ROUND,
            _ => FIRST_WORD,
        };
        let starting = !self.begun
            && self.lost.is_none()
            && self
                .first_asked_at
                .is_some_and(|asked_at| now.saturating_duration_since(asked_at) < limit);
        if green_screen && starting && on_its_way {
            return LinuxGlComposeOutcome::NotYet;
        }
        self.processor()
    }

    /// A green screen was switched on in this tick and nothing else changed. The
    /// processor needs over 100 ms for each of its pictures, so the last one
    /// stays while the chip draws one practice picture, for [`HOLD`] at most.
    /// Only if the chip was well with this scene until now.
    ///
    /// A held picture never outlives a Hide screen press. The last picture has
    /// to be one drawn under the privacy generation of this tick, and whatever
    /// raises that generation ends the hold. So does any other scene, and the
    /// same one is never held again. Nothing here starts a hold but this.
    fn begin_hold(&mut self, now: Instant, canvas: (u32, u32), layers: Vec<GpuLayer>) {
        let shown_now = self.shown.is_some_and(|shown| {
            shown.of_the_scene && shown.privacy_generation == self.privacy_generation
        });
        let chip_is_well = self.lost.is_none()
            && matches!(&self.state, ChipState::Warming(warming)
                if warming.answers_well && !warming.doubted && warming.in_flight.is_none());
        let holds = shown_now && chip_is_well && self.held.as_ref() != Some(&self.scene);
        self.practise(now, canvas, layers, holds);
        if holds
            && matches!(&self.state, ChipState::Warming(warming) if warming.in_flight == Some(now))
        {
            self.hold = Some(now);
            self.held = Some(self.scene.clone());
        }
    }

    /// The chip draws, but slowly, and now another scene. It may have passed
    /// only beside a processor that was slower still: compare them again. Not
    /// for a green screen: the processor takes longer for it than the chip, and
    /// its first picture alone would be a stop (62 to 375 ms).
    fn compare_again(&mut self, now: Instant, canvas: (u32, u32), layers: &[GpuLayer]) {
        if !matches!(&self.state, ChipState::On { slow, scene, .. }
            if *slow >= SLOW_PICTURES && *scene != scene_shape(canvas, layers))
            || has_green_screen(layers)
        {
            return;
        }
        if let ChipState::On {
            worker, owes_clear, ..
        } = std::mem::replace(&mut self.state, ChipState::Unopened)
        {
            self.state = ChipState::Warming(Warming {
                awake: true,
                proven: true,
                owes_clear,
                ..Warming::new(worker, now)
            });
            // It was in use: this is no late switch.
            self.needs_the_chip = true;
            self.too_late = false;
        }
    }

    /// Ask for a worker, and hand it the scene for its first round.
    fn begin_opening(&mut self, now: Instant, canvas: (u32, u32), layers: Vec<GpuLayer>) {
        let shape = scene_shape(canvas, &layers);
        let drawing = drawing(&layers);
        let processor_took = ProcessorTook::unknown(&layers);
        // What the chip can take is known once it is open: the worker checks.
        let any_size = u32::MAX;
        let generation = self.privacy_generation;
        if let Some(scene) =
            GpuCompositeRequest::scene(canvas, layers, generation, any_size, &mut Vec::new())
        {
            if let (ChipState::Resting { .. }, Some(lost)) = (&self.state, &mut self.lost) {
                lost.tries += 1;
            }
            self.first_asked_at.get_or_insert(now);
            self.releases = releases();
            self.state = ChipState::Opening(Opening {
                opened: (self.open)(scene, ROUND),
                asked_at: now,
                scene: shape,
                drawing,
                processor_took,
                stale: false,
            });
        }
    }

    fn practise(
        &mut self,
        now: Instant,
        canvas: (u32, u32),
        layers: Vec<GpuLayer>,
        only_one: bool,
    ) {
        let ChipState::Warming(warming) = &mut self.state else {
            return;
        };
        warming.scene_at = Some(now);
        if self.too_late || warming.in_flight.is_some() || warming.owes_clear {
            return;
        }
        let scene = scene_shape(canvas, &layers);
        if self.rejected.as_ref() == Some(&scene) {
            return;
        }
        if warming
            .outdone
            .as_ref()
            .is_some_and(|outdone| now < outdone.until && outdone.scene == scene)
        {
            return;
        }
        let proving = warming.good >= GOOD_PRACTICES;
        if proving && now.saturating_duration_since(warming.idle_since) < PROOF_EVERY {
            return;
        }
        // The sources are shared with the picture the processor draws; the
        // output is the worker's own and stays there.
        let missing = match proving || only_one {
            true => 1,
            false => u32::from(!warming.awake) + GOOD_PRACTICES - warming.good,
        };
        let drawing = drawing(&layers);
        let processor_took = ProcessorTook::unknown(&layers);
        if let Some(request) = GpuCompositeRequest::scene(
            canvas,
            layers,
            self.privacy_generation,
            warming.worker.max_texture_size(),
            &mut Vec::new(),
        ) && warming.worker.practise(request, missing)
        {
            warming.in_flight = Some(now);
            warming.quick = false;
            warming.processor_took = processor_took;
            warming.scene = scene;
            warming.drawing = drawing;
            warming.outdone = None;
        }
    }
}

pub(super) enum LinuxGlComposeOutcome {
    Composed(GpuCompositeOutput),
    UseCpu,
    Fallback(&'static str),
    /// No picture in this tick: the first ones are the chip's, in a moment.
    NotYet,
    /// The last picture stays for this tick. It is repeated, and that is late.
    Held,
}

pub(super) fn try_linux_gl_compose<W: ChipWorker>(
    slot: &mut LinuxGlCompositorSlot<W>,
    now: Instant,
    frame_interval: Duration,
    inputs: CompositorRenderInputs<'_>,
    editor_chrome: &[ChromeQuad],
    // Nothing but this picture is drawn from the scene: no separate files, no
    // second picture for a stream. Those would stand still too, or have the
    // processor draw the green screen anyway.
    may_hold: bool,
    bytes: &mut Vec<u8>,
) -> LinuxGlComposeOutcome {
    let Some(layers) = linux_scene_layers(inputs, editor_chrome) else {
        return LinuxGlComposeOutcome::UseCpu;
    };
    slot.good_under = frame_interval / 2;
    let canvas = (inputs.width, inputs.height);
    let green_screen = has_green_screen(&layers);
    let switched_on = slot.observe_scene(
        now,
        scene_shape(canvas, &layers),
        framing(&layers),
        green_screen,
    );
    slot.look(now, true);
    if !matches!(slot.state, ChipState::On { .. })
        && slot.rejected.is_some()
        && slot.rejected == Some(scene_shape(canvas, &layers))
    {
        return LinuxGlComposeOutcome::UseCpu;
    }
    let due = match &slot.state {
        ChipState::Unopened => true,
        ChipState::Resting { until } => slot.comes_back && now >= *until,
        _ => false,
    };
    if due && !slot.too_late {
        slot.begin_opening(now, canvas, layers.clone());
    }
    slot.compare_again(now, canvas, &layers);
    let privacy_generation = slot.privacy_generation;
    let (worker, pictures, slow, scene, patience) = match &mut slot.state {
        ChipState::On {
            worker,
            pictures,
            slow,
            scene,
            patience,
            ..
        } => (worker, pictures, slow, scene, patience),
        ChipState::Warming(_) => {
            if switched_on && may_hold {
                slot.begin_hold(now, canvas, layers);
            } else {
                slot.practise(now, canvas, layers, false);
            }
            return slot.meanwhile(now, green_screen);
        }
        _ => return slot.meanwhile(now, green_screen),
    };
    let shape = scene_shape(canvas, &layers);
    let drawing = drawing(&layers);
    if *scene != shape || patience.drawing != drawing {
        // Nothing is known of the processor with this one.
        *patience = Patience {
            drawing,
            ..Patience::default()
        };
        *scene = shape;
    }
    if patience.is_the_processors(now) {
        return LinuxGlComposeOutcome::UseCpu;
    }
    let Some(mut request) = GpuCompositeRequest::scene(
        canvas,
        layers,
        privacy_generation,
        worker.max_texture_size(),
        bytes,
    ) else {
        return LinuxGlComposeOutcome::UseCpu;
    };
    // A green screen takes the processor longer than most late pictures.
    if !green_screen {
        request.may_wait = patience.may_wait(frame_interval);
    }
    match worker.composite(request) {
        Ok(output) => {
            *pictures += 1;
            slot.begun = true;
            slot.drew = true;
            slot.shown = Some(Shown {
                privacy_generation,
                of_the_scene: true,
            });
            let took = output.upload_us + output.render_us + output.readback_us;
            *slow = match u128::from(took) > frame_interval.as_micros() {
                true => *slow + 1,
                false => 0,
            };
            if !green_screen && patience.ends_after(now, output.waited, frame_interval) {
                // This one is there and is shown. The next is the processor's.
                slot.lose(now, ChipLoss::new(ChipLimit::Late, output.waited));
            }
            LinuxGlComposeOutcome::Composed(output)
        }
        Err((reason, recycled)) => {
            if let Some(buffer) = recycled {
                *bytes = buffer;
            }
            bytes.resize(raw_yuv420p_len(inputs.width, inputs.height), 0);
            if reason == GpuFallbackReason::ContextLost {
                let loss = worker.take_loss();
                slot.lose(now, loss);
                return slot.processor();
            }
            reason.fallback_message().map_or(
                LinuxGlComposeOutcome::UseCpu,
                LinuxGlComposeOutcome::Fallback,
            )
        }
    }
}

#[cfg(test)]
impl<W: ChipWorker> LinuxGlCompositorSlot<W> {
    pub(super) fn is_unopened(&self) -> bool {
        matches!(self.state, ChipState::Unopened)
    }

    pub(super) fn is_resting(&self) -> bool {
        matches!(self.state, ChipState::Resting { .. })
    }

    pub(super) fn switch_off(&mut self, reason: GpuFallbackReason) {
        self.state = ChipState::Off(reason);
    }

    pub(super) fn lose_the_driver(&mut self, now: Instant) {
        self.lose(now, ChipLoss::error("test"));
    }

    pub(super) fn seen(&self) -> ([bool; 2], u64) {
        (self.present, self.privacy_generation)
    }
}

#[cfg(test)]
#[path = "compositor_linux_gl_slot_tests.rs"]
mod tests;

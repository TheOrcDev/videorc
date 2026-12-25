//! The slot with a fake worker and a clock the test sets: no graphics chip,
//! no waiting.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::tests::{screen_crop_inputs, test_scene_snapshot};
use super::super::{
    BannerDraw, CompositorSceneSnapshot, FrameStore, composite_overlays,
    render_compositor_yuv420p_frame,
};
use super::*;
use crate::protocol::LayoutPreset;

const FRAME: Duration = Duration::from_nanos(33_333_333);
/// One to wake the chip, and the ones that count.
const ROUND: usize = 1 + GOOD_PRACTICES as usize;
const CANVAS: (u32, u32) = (16, 8);
/// What the processor has in the buffer it is about to draw into.
const UNTOUCHED: u8 = 0xee;
/// Every byte of a picture the fake chip hands out.
const CHIP: u8 = 0x42;

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[derive(Default)]
struct Chip {
    /// Answers not looked at yet: when they are there, and what they say.
    answer: Option<(Instant, PracticeAnswer)>,
    /// How long practice pictures take from now on.
    practice_takes: Duration,
    /// Practice pictures are taken but never answered.
    silent: bool,
    /// The worker has not got to its last command yet: nothing more fits.
    full: bool,
    practices: Vec<u64>,
    clearings: Vec<&'static str>,
    pictures: Vec<u64>,
    fails_with: Option<ChipLoss>,
    /// It turns every scene down.
    rejects: bool,
    abandoned: usize,
    closed: usize,
    now: Option<Instant>,
}

/// Where the answer to one opening goes.
type Opener = mpsc::Sender<Result<FakeWorker, OpenFailure>>;

/// The chip outlives its workers, so a test can look at it at any time.
#[derive(Clone, Default)]
struct Bench {
    chip: Arc<Mutex<Chip>>,
    opening: Arc<Mutex<Vec<Opener>>>,
}

struct FakeWorker(Arc<Mutex<Chip>>);

impl FakeWorker {
    /// Also after a test failed with the chip in its hand: the slot still lets
    /// its worker go then, and a second panic would end every other test too.
    fn chip(&self) -> MutexGuard<'_, Chip> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ChipWorker for FakeWorker {
    fn max_texture_size(&self) -> u32 {
        4096
    }

    fn composite(
        &mut self,
        request: GpuCompositeRequest,
    ) -> Result<GpuCompositeOutput, (GpuFallbackReason, Option<Vec<u8>>)> {
        let mut chip = self.chip();
        if let Some(loss) = &chip.fails_with {
            // A worker whose wait ran out answers, and gives the buffer back
            // empty. One that is stuck keeps it.
            let mut recycled = request.output_i420;
            recycled.clear();
            let recycled = (loss.limit == ChipLimit::Wait).then_some(recycled);
            return Err((GpuFallbackReason::ContextLost, recycled));
        }
        chip.pictures.push(request.privacy_generation);
        let mut i420 = request.output_i420;
        i420.fill(CHIP);
        Ok(GpuCompositeOutput {
            i420,
            preview_bgra: None,
            upload_us: 0,
            render_us: 0,
            readback_us: 0,
            cache_hits: 0,
            cache_misses: 0,
        })
    }

    fn take_loss(&mut self) -> ChipLoss {
        self.chip().fails_with.take().expect("a loss")
    }

    fn close(self) {
        self.chip().closed += 1;
    }

    fn practise(&mut self, request: GpuCompositeRequest) -> bool {
        let mut chip = self.chip();
        assert!(chip.answer.is_none(), "one practice picture at a time");
        assert!(
            request.output_i420.is_empty(),
            "a practice picture has no buffer of the program's"
        );
        if chip.full {
            return false;
        }
        chip.practices.push(request.privacy_generation);
        if !chip.silent {
            let took = chip.practice_takes;
            let ready_at = chip.now.expect("the time of this tick") + took;
            let outcome = match chip.rejects {
                true => PracticeOutcome::Rejected,
                false => PracticeOutcome::Drawn,
            };
            chip.answer = Some((ready_at, PracticeAnswer { took, outcome }));
        }
        true
    }

    fn practice_answer(&mut self) -> Option<PracticeAnswer> {
        let mut chip = self.chip();
        let now = chip.now.expect("the time of this tick");
        chip.answer
            .take_if(|(ready_at, _)| *ready_at <= now)
            .map(|(_, answer)| answer)
    }

    fn forget_sources(&mut self) -> bool {
        let mut chip = self.chip();
        if !chip.full {
            chip.clearings.push("told");
        }
        !chip.full
    }

    fn abandon(self) {
        let mut chip = self.chip();
        chip.abandoned += 1;
        chip.answer = None;
    }
}

impl Bench {
    fn chip(&self) -> MutexGuard<'_, Chip> {
        self.chip.lock().unwrap()
    }

    fn opened(&self) -> usize {
        self.opening.lock().unwrap().len()
    }

    /// The answer of the last worker that was asked for.
    fn answer_opening(&self, answer: Result<(), OpenFailure>) {
        let opening = self.opening.lock().unwrap();
        let answer = answer.map(|()| FakeWorker(self.chip.clone()));
        let _ = opening.last().expect("a worker was asked for").send(answer);
    }
}

/// A render loop at 30 fps that shows one screen.
struct Loop {
    slot: LinuxGlCompositorSlot<FakeWorker>,
    bench: Bench,
    now: Instant,
    started: Instant,
    privacy: ScreenPrivacyView,
    scene: CompositorSceneSnapshot,
    screen: FrameHandle<PreviewScreenPixelFormat>,
    screen_key: SourceKey,
    cameras: Vec<SeenCamera>,
    /// Something the chip cannot draw is on top.
    chrome: Vec<ChromeQuad>,
    canvas: (u32, u32),
}

#[derive(Debug, PartialEq, Eq)]
enum Drawn {
    Chip,
    Processor,
    /// The processor, and Health is told so.
    Fallback,
}

impl Loop {
    fn new() -> Self {
        let bench = Bench::default();
        let opening = bench.opening.clone();
        let now = Instant::now();
        Self {
            slot: LinuxGlCompositorSlot::opening_with(Arc::new(move || {
                let (opened, answer) = mpsc::channel();
                opening.lock().unwrap().push(opened);
                answer
            })),
            bench,
            now,
            started: now,
            privacy: ScreenPrivacyView {
                hidden: false,
                span: 0,
                shown_at: None,
            },
            scene: test_scene_snapshot(LayoutPreset::ScreenOnly, Some("screen-1"), None),
            screen: FrameStore::new(0).publish(
                1,
                CANVAS.0,
                CANVAS.1,
                PreviewScreenPixelFormat::Bgra8,
                now,
                vec![90; (CANVAS.0 * CANVAS.1 * 4) as usize],
            ),
            screen_key: SourceKey::screen("screen-1"),
            cameras: Vec::new(),
            chrome: Vec::new(),
            canvas: CANVAS,
        }
    }

    /// One whose worker opened and passed its practice.
    fn on_the_chip() -> Self {
        let mut this = Self::new();
        assert_eq!(this.tick(), Drawn::Processor);
        this.bench.answer_opening(Ok(()));
        this.practise_until_on(Drawn::Processor);
        this
    }

    fn practise_until_on(&mut self, meanwhile: Drawn) {
        let before = self.bench.chip().practices.len();
        for _ in 0..ROUND {
            assert_eq!(self.tick(), meanwhile);
        }
        assert_eq!(self.tick(), Drawn::Chip);
        let practised = self.bench.chip().practices.len() - before;
        assert_eq!(practised, ROUND);
    }

    fn tick(&mut self) -> Drawn {
        self.tick_drawn_in(ms(1))
    }

    /// One tick for which the processor would need `processor`.
    fn tick_drawn_in(&mut self, processor: Duration) -> Drawn {
        self.next_tick();
        let mut bytes = vec![UNTOUCHED; raw_yuv420p_len(self.canvas.0, self.canvas.1)];
        let len = bytes.len();
        let inputs = screen_crop_inputs(&self.scene, &self.screen, self.canvas.0, self.canvas.1);
        let outcome = try_linux_gl_compose(
            &mut self.slot,
            self.now,
            FRAME,
            inputs,
            &self.chrome,
            &mut bytes,
        );
        let drawn = match outcome {
            LinuxGlComposeOutcome::Composed(output) => {
                assert!(output.i420.iter().all(|byte| *byte == CHIP));
                return Drawn::Chip;
            }
            LinuxGlComposeOutcome::UseCpu => Drawn::Processor,
            LinuxGlComposeOutcome::Fallback(reason) => {
                assert!(reason.contains("GLES"), "{reason}");
                Drawn::Fallback
            }
        };
        assert_eq!(bytes.len(), len);
        assert!(
            bytes.iter().all(|byte| *byte != CHIP),
            "a practice picture got out"
        );
        self.slot.processor_drew(self.now, processor);
        drawn
    }

    fn next_tick(&mut self) {
        self.now += FRAME;
        self.bench.chip().now = Some(self.now);
        self.slot.observe_sources(
            self.now,
            self.privacy,
            Some(&self.screen_key),
            Some(&self.screen),
            self.cameras.clone(),
        );
    }

    /// One tick as the program draws it, with `banners` on top: the finished
    /// picture, and the one the processor draws alone.
    fn program(&mut self, banners: &[BannerDraw]) -> (Drawn, Vec<u8>, Vec<u8>) {
        self.next_tick();
        let (width, height) = self.canvas;
        let inputs = CompositorRenderInputs {
            banners,
            ..screen_crop_inputs(&self.scene, &self.screen, width, height)
        };
        let mut alone = vec![UNTOUCHED; raw_yuv420p_len(width, height)];
        render_compositor_yuv420p_frame(inputs, &mut alone);
        let mut bytes = vec![UNTOUCHED; alone.len()];
        let outcome =
            render_linux_program(&mut self.slot, self.now, FRAME, inputs, &[], &mut bytes);
        let drawn = match outcome {
            LinuxGlComposeOutcome::Composed(_) => Drawn::Chip,
            LinuxGlComposeOutcome::UseCpu => Drawn::Processor,
            LinuxGlComposeOutcome::Fallback(_) => Drawn::Fallback,
        };
        (drawn, bytes, alone)
    }

    /// Tick for `long`, all of it on the processor. How often a worker was
    /// asked for in that time.
    fn rest(&mut self, long: Duration) -> usize {
        let before = self.bench.opened();
        let until = self.now + long;
        while self.now + FRAME < until {
            assert_eq!(self.tick(), Drawn::Fallback);
        }
        self.bench.opened() - before
    }

    /// How long the chip rests before it is opened again.
    fn pause(&mut self) -> Duration {
        let since = self.now;
        let before = self.bench.opened();
        while self.bench.opened() == before {
            assert_eq!(self.tick(), Drawn::Fallback);
            assert!(self.now - since < ms(400_000), "never tried again");
        }
        self.now - since
    }
}

#[track_caller]
fn assert_about(actual: Duration, expected: Duration) {
    let off = actual.abs_diff(expected);
    assert!(off <= FRAME * 2, "{actual:?} is not about {expected:?}");
}

#[test]
fn a_slow_first_picture_is_the_processors_until_the_chip_has_proved_itself() {
    let mut run = Loop::new();
    // Opening takes a while, and the first picture 700 ms.
    for _ in 0..5 {
        assert_eq!(run.tick(), Drawn::Processor);
    }
    run.bench.answer_opening(Ok(()));
    run.bench.chip().practice_takes = ms(700);
    assert_eq!(run.tick(), Drawn::Processor);
    run.bench.chip().practice_takes = ms(4);
    let mut waited = 0;
    while run.tick() != Drawn::Chip {
        waited += 1;
        assert!(waited < 60, "the chip never took over");
    }
    assert!(run.now - run.started > ms(700));
    let chip = run.bench.chip();
    assert_eq!(chip.practices.len(), ROUND);
    assert_eq!((chip.pictures.len(), chip.abandoned), (1, 0));
    assert_eq!(run.bench.opened(), 1);
}

#[test]
fn a_lost_chip_rests_and_comes_back_after_three_quick_practice_pictures() {
    for limit in [ChipLimit::Wait, ChipLimit::Picture, ChipLimit::Error] {
        let mut run = Loop::on_the_chip();
        for _ in 0..10 {
            assert_eq!(run.tick(), Drawn::Chip);
        }
        run.bench.chip().fails_with = Some(ChipLoss::new(limit, ms(500)));
        assert_eq!(run.tick(), Drawn::Fallback);
        assert_eq!(run.bench.chip().abandoned, 1);
        assert_about(run.pause(), PAUSES[0]);
        run.bench.answer_opening(Ok(()));
        run.practise_until_on(Drawn::Fallback);
        assert_eq!(run.bench.opened(), 2);
    }
}

#[test]
fn a_chip_that_stays_slow_is_never_used_and_its_pauses_grow() {
    let mut run = Loop::new();
    run.bench.chip().practice_takes = ms(150);
    run.tick();
    run.bench.answer_opening(Ok(()));
    // A run starts on the processor; it is a fallback once the chip failed.
    while run.tick() == Drawn::Processor {}
    assert!(run.slot.is_resting());
    let mut pauses = PAUSES.to_vec();
    pauses.push(PAUSES[5]);
    for pause in pauses {
        assert_about(run.pause(), pause);
        run.bench.answer_opening(Ok(()));
        let since = run.now;
        while !run.slot.is_resting() {
            assert_eq!(run.tick(), Drawn::Fallback);
        }
        assert!(run.now - since < PRACTICE_LIMIT * 2);
    }
    assert!(run.bench.chip().pictures.is_empty());

    // Good for less than five minutes: the pauses go on from where they were.
    for (good_for, next) in [(ms(200_000), PAUSES[5]), (GOOD_FOR + ms(100), PAUSES[0])] {
        run.pause();
        run.bench.answer_opening(Ok(()));
        run.bench.chip().practice_takes = ms(4);
        run.practise_until_on(Drawn::Fallback);
        let until = run.now + good_for;
        while run.now < until {
            assert_eq!(run.tick(), Drawn::Chip);
        }
        run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Wait, ms(250)));
        assert_eq!(run.tick(), Drawn::Fallback);
        let since = run.now;
        let ChipState::Resting { until } = run.slot.state else {
            panic!("the chip rests");
        };
        assert_eq!(until - since, next);
    }
}

#[test]
fn practice_is_measured_against_the_frame_and_the_processor() {
    // (a practice picture, the processor's own of that tick, good enough?)
    for (chip, processor, good) in [
        (ms(16), ms(1), true),
        (ms(20), ms(1), false),
        // 4K: over half a frame, yet the chip is the quicker of the two.
        (ms(20), ms(30), true),
        (ms(31), ms(30), false),
        // Never one that comes near the limits, however slow the processor.
        (ms(100), ms(400), true),
        (ms(101), ms(400), false),
    ] {
        let mut run = Loop::new();
        run.bench.chip().practice_takes = chip;
        run.tick();
        run.bench.answer_opening(Ok(()));
        let mut used = false;
        for _ in 0..40 {
            used |= run.tick_drawn_in(processor) == Drawn::Chip;
        }
        assert_eq!(used, good, "chip {chip:?}, processor {processor:?}");
    }
}

#[test]
fn a_chip_the_processor_outdoes_is_not_lost_and_is_asked_again_when_it_matters() {
    // One camera in 4K: the chip is well, the processor only copies.
    let outdone = |lost: bool| {
        let mut run = if lost {
            let mut run = Loop::on_the_chip();
            run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Wait, ms(250)));
            run.tick();
            run.pause();
            run
        } else {
            let mut run = Loop::new();
            run.tick();
            run
        };
        run.bench.answer_opening(Ok(()));
        run.bench.chip().practice_takes = ms(20);
        for _ in 0..5 {
            run.tick_drawn_in(ms(4));
        }
        assert!(
            matches!(&run.slot.state, ChipState::Warming(warming) if warming.outdone.is_some())
        );
        run
    };
    for lost in [false, true] {
        // Not a loss, so nothing to report, and only a few pictures a minute.
        let mut run = outdone(lost);
        assert_eq!(run.bench.chip().clearings, ["told"], "nothing stays in it");
        let (before, opened) = (run.bench.chip().practices.len(), run.bench.opened());
        let until = run.now + ms(60_000);
        while run.now < until {
            assert_eq!(run.tick_drawn_in(ms(4)), Drawn::Processor);
        }
        let practised = run.bench.chip().practices.len() - before;
        assert!((20..=28).contains(&practised), "{practised}");
        assert_eq!(run.bench.opened(), opened);
    }
    type Change = fn(&mut Loop);
    let no_change: Change = |_| {};
    let other_scene: Change = |run| run.canvas = (32, 16);
    for (change, processor, soon) in [
        (no_change, ms(4), false),
        (other_scene, ms(4), true),
        (no_change, ms(40), true),
    ] {
        let mut run = outdone(false);
        change(&mut run);
        // Slow to wake up, which is not held against it.
        run.bench.chip().practice_takes = ms(60);
        let mut used = false;
        for _ in 0..10 {
            let practised = run.bench.chip().practices.len();
            used |= run.tick_drawn_in(processor) == Drawn::Chip;
            if run.bench.chip().practices.len() > practised {
                run.bench.chip().practice_takes = ms(9);
            }
        }
        assert_eq!(used, soon, "processor {processor:?}");
    }
}

#[test]
fn one_slow_practice_picture_starts_the_count_again() {
    let mut run = Loop::new();
    run.tick();
    run.bench.answer_opening(Ok(()));
    for takes in [4, 4, 4, 25, 4, 4] {
        run.bench.chip().practice_takes = ms(takes);
        assert_eq!(run.tick(), Drawn::Processor);
    }
    run.bench.chip().practice_takes = ms(4);
    assert_eq!(run.tick(), Drawn::Processor);
    assert_eq!(run.tick(), Drawn::Chip);
}

#[test]
fn a_practice_picture_that_never_comes_is_given_up_after_five_seconds() {
    let mut run = Loop::new();
    run.bench.chip().silent = true;
    run.tick();
    run.bench.answer_opening(Ok(()));
    run.tick();
    let since = run.now;
    while !run.slot.is_resting() {
        run.tick();
    }
    assert_about(run.now - since, PRACTICE_LIMIT);
    let chip = run.bench.chip();
    assert_eq!((chip.practices.len(), chip.abandoned), (1, 1));
}

#[test]
fn a_stuck_worker_keeps_the_next_one_away() {
    let mut run = Loop::on_the_chip();
    run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Picture, ms(500)));
    assert_eq!(run.tick(), Drawn::Fallback);
    // The opener finds the old worker's lease taken and says so. The slot
    // rests again, asks once a pause, and nothing is drawn by a second worker.
    let before = run.bench.chip().practices.len();
    for pause in &PAUSES[..3] {
        assert_about(run.pause(), *pause);
        run.bench
            .answer_opening(Err(OpenFailure::Lost(ChipLoss::new(
                ChipLimit::Start,
                ms(500),
            ))));
        assert_eq!(run.tick(), Drawn::Fallback);
        assert!(run.slot.is_resting());
    }
    assert_eq!(run.bench.chip().practices.len(), before);
}

#[test]
fn an_opening_that_hangs_is_never_joined_by_a_second_one() {
    let mut run = Loop::on_the_chip();
    run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Picture, ms(500)));
    run.tick();
    run.pause();
    assert_eq!(run.rest(ms(60_000)), 0);
}

#[test]
fn what_is_off_stays_off() {
    for reason in [
        GpuFallbackReason::Disabled,
        GpuFallbackReason::NoHardware,
        GpuFallbackReason::SoftwareRenderer,
        GpuFallbackReason::Quarantined,
    ] {
        let mut run = Loop::new();
        run.tick();
        run.bench.answer_opening(Err(OpenFailure::Final(reason)));
        let until = run.now + PAUSES[5] * 2;
        while run.now < until {
            assert_eq!(run.tick(), Drawn::Processor);
        }
        assert_eq!(run.slot.off_reason(), Some(reason));
        assert_eq!(run.bench.opened(), 1);
    }
}

#[test]
fn hide_screen_and_a_new_source_clear_a_worker_that_practises() {
    type Edge = fn(&mut Loop);
    let hide: Edge = |run| {
        run.privacy.hidden = true;
        run.privacy.span += 1;
    };
    let other_screen: Edge = |run| run.screen_key = SourceKey::screen("screen-2");
    for edge in [hide, other_screen] {
        let mut run = Loop::new();
        run.tick();
        run.bench.answer_opening(Ok(()));
        // Two good ones, and the third is with the worker.
        for _ in 0..3 {
            assert_eq!(run.tick(), Drawn::Processor);
        }
        let old = run.bench.chip().practices[2];
        edge(&mut run);
        // The worker is told without waiting, and what it had proved is void:
        // it is not used before pictures that came after the clearing.
        run.bench.chip().full = true;
        assert_eq!(run.tick(), Drawn::Processor);
        assert!(run.bench.chip().clearings.is_empty());
        run.bench.chip().full = false;
        let used = (0..10).any(|_| run.tick() == Drawn::Chip);
        assert!(used, "the chip never took over");
        let chip = run.bench.chip();
        assert_eq!(chip.clearings, ["told"]);
        let after = chip
            .practices
            .iter()
            .filter(|generation| **generation > old);
        assert!(after.count() >= 2, "{:?}", chip.practices);
        assert!(chip.pictures.iter().all(|generation| *generation > old));
    }
}

#[test]
fn a_worker_that_draws_is_cleared_before_the_next_picture() {
    let mut run = Loop::on_the_chip();
    assert_eq!(run.tick(), Drawn::Chip);
    run.privacy.hidden = true;
    run.privacy.span += 1;
    assert_eq!(run.tick(), Drawn::Chip);
    assert_eq!(run.bench.chip().clearings, ["told"]);
    let [.., before, after] = run.bench.chip().pictures[..] else {
        panic!("two pictures");
    };
    assert!(
        after > before,
        "the picture itself asks for the clearing too"
    );

    // With nothing for the chip on screen it is told all the same, on a later
    // tick if it has not got to the command before.
    run.chrome = something_on_top();
    run.privacy.hidden = false;
    run.bench.chip().full = true;
    assert_eq!(run.tick(), Drawn::Processor);
    assert_eq!(run.bench.chip().clearings.len(), 1);
    run.bench.chip().full = false;
    run.tick();
    run.tick();
    assert_eq!(run.bench.chip().clearings, ["told", "told"]);
}

#[test]
fn a_scene_the_worker_turns_down_is_like_one_it_cannot_draw() {
    let mut run = Loop::new();
    run.bench.chip().rejects = true;
    run.tick();
    run.bench.answer_opening(Ok(()));
    let until = run.now + ms(60_000);
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Processor);
    }
    // Asked once; the worker, which never drew, is closed and stays so.
    {
        let chip = run.bench.chip();
        assert_eq!((chip.practices.len(), chip.abandoned), (1, 1));
    }
    assert!(run.slot.is_unopened());
    assert_eq!(run.bench.opened(), 1);
    run.bench.chip().rejects = false;
    run.canvas = (32, 16);
    run.tick();
    run.bench.answer_opening(Ok(()));
    run.practise_until_on(Drawn::Processor);
}

fn something_on_top() -> Vec<ChromeQuad> {
    vec![ChromeQuad {
        rect: crate::editor_chrome::ChromeRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        tone: crate::editor_chrome::ChromeTone::Light,
    }]
}

#[test]
fn the_end_of_a_run_waits_only_for_a_worker_that_draws() {
    let ends = |run: Loop| {
        let bench = run.bench.clone();
        let since = Instant::now();
        drop(run);
        assert!(since.elapsed() < ms(400), "it waited for the chip");
        let chip = bench.chip();
        (chip.abandoned, chip.closed)
    };
    assert_eq!(ends(Loop::on_the_chip()), (0, 1));
    // Still opening, and opened but not looked at yet.
    let mut run = Loop::new();
    run.tick();
    assert_eq!(ends(run), (0, 0));
    let mut run = Loop::new();
    run.tick();
    run.bench.answer_opening(Ok(()));
    assert_eq!(ends(run), (1, 0));
    // Before and after its first practice picture.
    for ticks in [1, 2] {
        let mut run = Loop::new();
        run.tick();
        run.bench.answer_opening(Ok(()));
        for _ in 0..ticks {
            run.tick();
        }
        assert_eq!(ends(run), (1, 0));
    }
}

#[test]
fn a_chip_about_as_quick_as_the_processor_does_not_practise_for_ever() {
    let mut run = Loop::new();
    run.tick();
    run.bench.answer_opening(Ok(()));
    // Two good ones, one that is not, and so on.
    let until = run.now + ms(60_000);
    while run.now < until {
        let practised = run.bench.chip().practices.len();
        run.bench.chip().practice_takes = ms(if practised.is_multiple_of(3) { 20 } else { 9 });
        assert_eq!(run.tick_drawn_in(ms(4)), Drawn::Processor);
    }
    let practised = run.bench.chip().practices.len();
    assert!((20..=80).contains(&practised), "{practised} in a minute");
    assert_eq!(run.bench.opened(), 1, "it is no loss");
}

#[test]
fn slow_practice_pictures_of_an_earlier_round_do_not_count() {
    let mut run = Loop::new();
    run.tick();
    run.bench.answer_opening(Ok(()));
    run.bench.chip().practice_takes = ms(700);
    run.tick();
    let spent = |run: &Loop| match &run.slot.state {
        ChipState::Warming(warming) => warming.spent,
        _ => panic!("the chip was given up"),
    };
    // With the one in flight that is 4.9 s of the 5.
    while spent(&run) < ms(4_000) {
        run.tick();
    }
    // Nothing for the chip to draw for a while, then a slow wake-up picture.
    run.chrome = something_on_top();
    let until = run.now + ms(3_000);
    while run.now < until {
        run.tick();
    }
    assert_eq!(spent(&run), Duration::ZERO);
    run.chrome.clear();
    run.tick();
    run.bench.chip().practice_takes = ms(4);
    let used = (0..60).any(|_| run.tick() == Drawn::Chip);
    assert!(used, "the chip never took over");
    assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 0));
}

#[test]
fn a_scene_the_worker_turns_down_is_no_fallback_after_a_loss_either() {
    let mut run = Loop::on_the_chip();
    run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Wait, ms(250)));
    assert_eq!(run.tick(), Drawn::Fallback);
    run.pause();
    run.bench.chip().rejects = true;
    run.bench.answer_opening(Ok(()));
    assert_eq!(run.tick(), Drawn::Fallback);
    let last = (0..5).map(|_| run.tick()).last();
    assert_eq!(last, Some(Drawn::Processor));
}

#[test]
fn an_unproven_worker_is_closed_when_it_has_nothing_to_practise_on() {
    let mut run = Loop::new();
    run.tick();
    run.bench.answer_opening(Ok(()));
    run.chrome = something_on_top();
    let since = run.now;
    while !run.slot.is_unopened() {
        assert_eq!(run.tick(), Drawn::Processor);
        assert!(run.now - since < IDLE_FOR * 2);
    }
    assert_eq!(run.bench.chip().abandoned, 1);
    // No loss: the next scene for the chip opens one at once.
    run.chrome.clear();
    assert_eq!(run.tick(), Drawn::Processor);
    assert_eq!(run.bench.opened(), 2);

    // One that has drawn may stay, but forgets what it drew.
    run.bench.answer_opening(Ok(()));
    run.tick();
    run.chrome = something_on_top();
    let until = run.now + ms(60_000);
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Processor);
    }
    assert_eq!(run.bench.chip().clearings, ["told"]);
    run.chrome.clear();
    let used = (0..5).any(|_| run.tick() == Drawn::Chip);
    assert!(used, "the chip never took over");
    assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (2, 1));
}

/// Half see-through, so one drawn twice, or not at all, shows.
fn banner() -> BannerDraw {
    BannerDraw {
        bitmap: Arc::new(crate::banner_prepare::BannerBitmap {
            width: 8,
            height: 4,
            bgra: Arc::new([250, 250, 250, 128].repeat(8 * 4)),
            revision: 1,
        }),
        slot: 1,
        image: (8, 4),
        rect: crate::overlay_layout::OverlayRect::new(0.25, 0.25, 0.5, 0.5),
        opacity: 1.0,
        scales_to_rect: false,
    }
}

#[test]
fn what_lies_on_top_is_added_once_whoever_drew_the_scene() {
    let mut run = Loop::on_the_chip();
    let banners = [banner()];
    let inputs = |banners| CompositorRenderInputs {
        banners,
        ..screen_crop_inputs(&run.scene, &run.screen, CANVAS.0, CANVAS.1)
    };
    let scene = vec![CHIP; raw_yuv420p_len(CANVAS.0, CANVAS.1)];
    let mut on_the_chips = scene.clone();
    composite_overlays(&inputs(&banners), &mut on_the_chips);
    assert_ne!(on_the_chips, scene);

    let (drawn, bytes, _) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Chip, &on_the_chips));
    let (drawn, bytes, _) = run.program(&[]);
    assert_eq!((drawn, &bytes), (Drawn::Chip, &scene));

    // The chip fails in the middle: that very picture is the processor's,
    // whole, and so is every one until the chip has proved itself again.
    for (limit, waited) in [(ChipLimit::Picture, 500), (ChipLimit::Wait, 250)] {
        run.bench.chip().fails_with = Some(ChipLoss::new(limit, ms(waited)));
        let (drawn, bytes, alone) = run.program(&banners);
        assert_eq!((drawn, &bytes), (Drawn::Fallback, &alone));
        run.pause();
        run.bench.answer_opening(Ok(()));
        for _ in 0..ROUND {
            let (drawn, bytes, alone) = run.program(&banners);
            assert_eq!((drawn, &bytes), (Drawn::Fallback, &alone));
        }
        let (drawn, bytes, _) = run.program(&banners);
        assert_eq!((drawn, &bytes), (Drawn::Chip, &on_the_chips));
    }

    // A canvas above the chip's limit, known only once the request is made.
    run.canvas = (4098, 8);
    let (drawn, bytes, alone) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Processor, &alone));
}

#[test]
fn something_new_on_top_is_no_other_scene_to_practise_on() {
    let run = Loop::new();
    let shape = |banners| {
        let inputs = CompositorRenderInputs {
            banners,
            ..screen_crop_inputs(&run.scene, &run.screen, CANVAS.0, CANVAS.1)
        };
        scene_shape(CANVAS, &linux_scene_layers(inputs, &[]).unwrap())
    };
    assert_eq!(shape(&[banner()]), shape(&[]));
}

#[test]
fn every_camera_that_goes_or_changes_clears_the_chip() {
    let seen = |capture, drawable| SeenCamera { capture, drawable };
    let both = vec![seen(1, true), seen(2, true)];
    for (what, after) in [
        ("the second one goes", vec![seen(1, true)]),
        ("the main one goes", vec![seen(2, true)]),
        (
            "the second one gets too old",
            vec![seen(1, true), seen(2, false)],
        ),
        (
            "the second one is another",
            vec![seen(1, true), seen(3, true)],
        ),
        ("they change places", vec![seen(2, true), seen(1, true)]),
        ("a third one comes", [&both[..], &[seen(3, true)]].concat()),
    ] {
        // While the chip draws: before the next picture, and only once.
        let mut run = Loop::new();
        run.cameras = both.clone();
        run.tick();
        run.bench.answer_opening(Ok(()));
        run.practise_until_on(Drawn::Processor);
        for _ in 0..5 {
            assert_eq!(run.tick(), Drawn::Chip);
        }
        assert!(run.bench.chip().clearings.is_empty(), "nothing changed");
        let before = *run.bench.chip().pictures.last().unwrap();
        run.cameras = after.clone();
        for _ in 0..5 {
            assert_eq!(run.tick(), Drawn::Chip);
        }
        {
            let chip = run.bench.chip();
            assert_eq!(chip.clearings, ["told"], "{what}");
            let new = &chip.pictures[chip.pictures.len() - 5..];
            assert!(new.iter().all(|picture| *picture > before), "{what}");
        }

        // While it practises: what it had proved is void.
        let mut run = Loop::new();
        run.cameras = both.clone();
        run.tick();
        run.bench.answer_opening(Ok(()));
        for _ in 0..3 {
            assert_eq!(run.tick(), Drawn::Processor);
        }
        let old = *run.bench.chip().practices.last().unwrap();
        run.cameras = after;
        let used = (0..10).any(|_| run.tick() == Drawn::Chip);
        assert!(used, "{what}: the chip never took over");
        let chip = run.bench.chip();
        assert_eq!(chip.clearings, ["told"], "{what}");
        assert!(chip.pictures.iter().all(|picture| *picture > old), "{what}");
    }
    // A camera that has its first picture again is no reason.
    let mut run = Loop::new();
    run.cameras = vec![seen(1, true), seen(2, false)];
    run.tick();
    run.bench.answer_opening(Ok(()));
    run.practise_until_on(Drawn::Processor);
    run.cameras = both;
    assert_eq!(run.tick(), Drawn::Chip);
    assert!(run.bench.chip().clearings.is_empty());
}

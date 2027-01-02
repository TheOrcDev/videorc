//! The slot with a fake worker and a clock the test sets: no graphics chip,
//! no waiting.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::tests::{screen_crop_inputs, test_scene_snapshot, test_scene_snapshot_of};
use super::super::{CompositorSceneSnapshot, FrameStore};
use super::*;
use crate::linux_gl_compositor::PracticeAnswer;
use crate::protocol::{LayoutPreset, LayoutSettings};

const FRAME: Duration = Duration::from_nanos(33_333_333);
const PRACTICES: usize = ROUND as usize;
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
    answers: VecDeque<(Instant, PracticeAnswer)>,
    /// How long the next practice pictures take, and all after them.
    takes: VecDeque<Duration>,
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
    /// What the chip says a shown picture took.
    picture_takes: Duration,
    /// How much of that its worker only waited for a core.
    without_a_core: Duration,
    /// How long the last shown picture might have waited.
    may_wait: Duration,
}

/// Where the answer to one opening goes, and its first round.
type Opener = (
    mpsc::Sender<Result<FakeWorker, OpenFailure>>,
    Option<(GpuCompositeRequest, u32)>,
);

/// The chip outlives its workers, so a test can look at it at any time.
#[derive(Clone, Default)]
struct Bench {
    chip: Arc<Mutex<Chip>>,
    opening: Arc<Mutex<Vec<Opener>>>,
}

struct FakeWorker(Arc<Mutex<Chip>>);

impl FakeWorker {
    /// Also after a failed assertion that held it: the slot's drop comes
    /// here, and a second panic there would end every other test as well.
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
        if chip.fails_with.is_some() {
            return Err((GpuFallbackReason::ContextLost, None));
        }
        chip.pictures.push(request.privacy_generation);
        chip.may_wait = request.may_wait;
        let mut i420 = request.output_i420;
        i420.fill(CHIP);
        Ok(GpuCompositeOutput {
            i420,
            preview_bgra: None,
            upload_us: 0,
            render_us: chip.picture_takes.as_micros() as u64,
            readback_us: 0,
            waited: chip.picture_takes.saturating_sub(chip.without_a_core),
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

    fn practise(&mut self, scene: GpuCompositeRequest, pictures: u32) -> bool {
        let mut chip = self.chip();
        assert!(chip.answers.is_empty(), "one round at a time");
        assert!(
            scene.output_i420.is_empty(),
            "a practice picture has no buffer of the program's"
        );
        if chip.full {
            return false;
        }
        let mut ready_at = chip.now.expect("the time of this tick");
        for nth in 1..=pictures {
            chip.practices.push(scene.privacy_generation);
            if chip.silent {
                break;
            }
            let took = chip.takes.pop_front().unwrap_or(chip.practice_takes);
            ready_at += took;
            let last = nth == pictures || took > PRACTICE_SLOW || chip.rejects;
            let outcome = match chip.rejects {
                true => PracticeOutcome::Rejected,
                false => PracticeOutcome::Drawn,
            };
            let answer = PracticeAnswer {
                took,
                outcome,
                last,
            };
            chip.answers.push_back((ready_at, answer));
            if last {
                break;
            }
        }
        true
    }

    fn practice_news(&mut self) -> PracticeNews {
        let mut chip = self.chip();
        let now = chip.now.expect("the time of this tick");
        match chip.answers.pop_front_if(|(ready_at, _)| *ready_at <= now) {
            Some((_, answer)) => PracticeNews::Answer(answer),
            None if chip.answers.is_empty() && !chip.silent => PracticeNews::Over,
            None => PracticeNews::Waiting,
        }
    }

    fn forget_sources(&mut self) -> bool {
        let mut chip = self.chip();
        // The picture it is at is the last one.
        let now = chip.now.expect("the time of this tick");
        chip.answers
            .retain(|(ready_at, answer)| *ready_at - answer.took <= now);
        if !chip.full {
            chip.clearings.push("told");
        }
        !chip.full
    }

    fn abandon(self) {
        let mut chip = self.chip();
        chip.abandoned += 1;
        chip.answers.clear();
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
        let mut opening = self.opening.lock().unwrap();
        let (opened, round) = opening.last_mut().expect("a worker was asked for");
        let answer = answer.map(|()| {
            let mut worker = FakeWorker(self.chip.clone());
            let (scene, pictures) = round.take().expect("its first round");
            assert!(worker.practise(scene, pictures));
            worker
        });
        let _ = opened.send(answer);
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
    camera: Option<FrameHandle<PreviewCameraPixelFormat>>,
    /// Something the chip cannot draw is on top.
    chrome: Vec<ChromeQuad>,
    canvas: (u32, u32),
    /// A recording or stream takes the pictures.
    records: bool,
    /// Separate files or a second picture for a stream are drawn too.
    more_outputs: bool,
    /// The screen's capture is gone.
    screen_gone: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Drawn {
    Chip,
    Processor,
    /// The processor, and Health is told so.
    Fallback,
    /// No picture yet.
    Nothing,
    /// The last picture stays.
    Held,
}

impl Loop {
    fn new() -> Self {
        let bench = Bench::default();
        let opening = bench.opening.clone();
        let now = Instant::now();
        let mut slot = LinuxGlCompositorSlot::opening_with(Arc::new(move |scene, pictures| {
            let (opened, answer) = mpsc::channel();
            let round = Some((scene, pictures));
            opening.lock().unwrap().push((opened, round));
            answer
        }));
        slot.comes_back = true;
        Self {
            slot,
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
            camera: None,
            chrome: Vec::new(),
            canvas: CANVAS,
            records: false,
            more_outputs: false,
            screen_gone: false,
        }
    }

    /// One whose worker opened and passed its practice.
    fn on_the_chip() -> Self {
        let mut this = Self::new();
        assert_eq!(this.tick(), Drawn::Processor);
        this.opens_and_takes_over();
        this
    }

    /// The worker that was asked for opens, and is quick.
    fn opens_and_takes_over(&mut self) {
        let before = self.bench.chip().practices.len();
        self.bench.answer_opening(Ok(()));
        assert_eq!(self.tick(), Drawn::Chip);
        let practised = self.bench.chip().practices.len() - before;
        assert_eq!(practised, PRACTICES);
    }

    /// The same after a loss: it has to be quick for a while.
    fn opens_and_comes_back(&mut self) {
        let before = self.bench.chip().practices.len();
        let since = self.now;
        self.bench.answer_opening(Ok(()));
        while self.tick() == Drawn::Fallback {
            assert!(self.now - since < PROOF * 2, "the chip never took over");
        }
        assert!(self.now - since >= PROOF);
        assert!(self.now - since < PROOF + PROOF_EVERY + FRAME * 3);
        let practised = self.bench.chip().practices.len() - before;
        assert!(
            (PRACTICES + 5..=PRACTICES + 10).contains(&practised),
            "{practised}"
        );
    }

    fn tick(&mut self) -> Drawn {
        self.tick_drawn_in(ms(1))
    }

    /// A tick of a run nobody takes pictures of.
    fn tick_without_a_picture(&mut self) {
        self.now += FRAME;
        self.bench.chip().now = Some(self.now);
        self.slot.observe_sources(
            self.now,
            self.records,
            self.privacy,
            [Some(&self.screen_key), None],
            (!self.screen_gone).then_some(&self.screen),
            None,
        );
    }

    /// One tick for which the processor would need `processor`.
    fn tick_drawn_in(&mut self, processor: Duration) -> Drawn {
        self.tick_without_a_picture();
        let mut bytes = vec![UNTOUCHED; raw_yuv420p_len(self.canvas.0, self.canvas.1)];
        let len = bytes.len();
        let inputs = CompositorRenderInputs {
            camera_frame: self.camera.as_ref(),
            ..screen_crop_inputs(&self.scene, &self.screen, self.canvas.0, self.canvas.1)
        };
        let outcome = try_linux_gl_compose(
            &mut self.slot,
            self.now,
            FRAME,
            inputs,
            &self.chrome,
            !self.more_outputs,
            &mut bytes,
        );
        let drawn = match outcome {
            LinuxGlComposeOutcome::Composed(output) => {
                assert!(output.i420.iter().all(|byte| *byte == CHIP));
                return Drawn::Chip;
            }
            LinuxGlComposeOutcome::NotYet => return Drawn::Nothing,
            LinuxGlComposeOutcome::Held => return Drawn::Held,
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
    run.bench.chip().takes = [ms(700)].into();
    run.bench.chip().practice_takes = ms(4);
    run.bench.answer_opening(Ok(()));
    let mut waited = 0;
    while run.tick() != Drawn::Chip {
        waited += 1;
        assert!(waited < 60, "the chip never took over");
    }
    assert!(run.now - run.started > ms(700));
    let chip = run.bench.chip();
    assert_eq!(chip.practices.len(), PRACTICES);
    assert_eq!((chip.pictures.len(), chip.abandoned), (1, 0));
    assert_eq!(run.bench.opened(), 1);
}

/// The app: one loss, and the processor draws until the run ends.
#[test]
fn a_lost_chip_stays_away_in_the_app() {
    let app = LinuxGlCompositorSlot::default().comes_back;
    assert!(!app);

    let mut drawing = Loop::on_the_chip();
    drawing.slot.comes_back = app;
    drawing.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Wait, ms(250)));
    assert_eq!(drawing.tick(), Drawn::Fallback);
    assert_eq!(drawing.rest(PAUSES[5] * 2), 0);

    // The same for one that never got as far as drawing.
    let mut opening = Loop::new();
    opening.slot.comes_back = app;
    assert_eq!(opening.tick(), Drawn::Processor);
    let refused = ChipLoss::new(ChipLimit::Start, ms(2_000));
    opening
        .bench
        .answer_opening(Err(OpenFailure::Lost(refused)));
    assert_eq!(opening.tick(), Drawn::Fallback);
    assert_eq!(opening.rest(PAUSES[5] * 2), 0);

    // The next run begins afresh.
    Loop::on_the_chip();
}

#[test]
fn a_lost_chip_rests_and_comes_back_after_two_quick_seconds() {
    for limit in [ChipLimit::Wait, ChipLimit::Picture, ChipLimit::Error] {
        let mut run = Loop::on_the_chip();
        for _ in 0..10 {
            assert_eq!(run.tick(), Drawn::Chip);
        }
        run.bench.chip().fails_with = Some(ChipLoss::new(limit, ms(500)));
        assert_eq!(run.tick(), Drawn::Fallback);
        assert_eq!(run.bench.chip().abandoned, 1);
        assert_about(run.pause(), PAUSES[0]);
        run.opens_and_comes_back();
        assert_eq!(run.bench.opened(), 2);
    }
}

/// Another program keeps the chip busy and leaves a gap of 50 ms.
#[test]
fn a_chip_that_was_slow_is_not_used_for_one_quick_moment() {
    // Until the chip draws, and how many practice pictures that took.
    let until_used = |takes: &[u64], processor: Duration| {
        let mut run = Loop::new();
        run.tick();
        run.bench.chip().takes = takes.iter().copied().map(ms).collect();
        run.bench.chip().practice_takes = ms(4);
        run.bench.answer_opening(Ok(()));
        let since = run.now;
        while run.tick_drawn_in(processor) != Drawn::Chip {
            assert!(run.now - since < ms(9_000), "the chip never took over");
        }
        assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 0));
        (run.now - since, run.bench.chip().practices.len())
    };
    // One to wake it, then the slow one, and quick ones from there on.
    for slow in [120, 357] {
        let (time, pictures) = until_used(&[4, slow], ms(1));
        assert!(time >= PROOF + ms(slow), "{time:?}");
        assert!(time < PROOF + ms(slow) + PROOF_EVERY * 2, "{time:?}");
        assert!(pictures <= 16, "{pictures}");
    }
    // Slow again after a second: the two seconds start again.
    let mut takes = vec![4, 357];
    takes.extend([4; 8]);
    takes.push(150);
    let (time, _) = until_used(&takes, ms(1));
    assert!(time > PROOF + ms(1_300), "{time:?}");
    // One that was only a little slower than the processor was not slow, and
    // where the processor cannot keep up either, waiting helps nobody.
    for (takes, processor) in [([4, 25], ms(1)), ([4, 120], ms(80)), ([4, 357], ms(80))] {
        let (time, _) = until_used(&takes, processor);
        assert!(time < ms(600), "{takes:?} {processor:?}: {time:?}");
    }
}

#[test]
fn a_chip_that_stays_slow_is_never_used_and_its_pauses_grow() {
    let mut run = Loop::new();
    run.bench.chip().practice_takes = ms(250);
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
        run.bench.chip().practice_takes = ms(4);
        run.opens_and_comes_back();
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
        // A busy machine: both are slow, and the chip still is the way out.
        (ms(150), ms(220), true),
        // Never one that comes near the limits, however slow the processor.
        (ms(200), ms(400), true),
        (ms(201), ms(400), false),
    ] {
        let mut run = Loop::new();
        run.bench.chip().practice_takes = chip;
        run.tick_drawn_in(processor);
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
        run.bench.chip().practice_takes = ms(20);
        run.bench.answer_opening(Ok(()));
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
        run.bench.chip().takes = [ms(60)].into();
        run.bench.chip().practice_takes = ms(9);
        let mut used = false;
        for _ in 0..10 {
            used |= run.tick_drawn_in(processor) == Drawn::Chip;
        }
        assert_eq!(used, soon, "processor {processor:?}");
    }
}

#[test]
fn one_slow_practice_picture_starts_the_count_again() {
    let mut run = Loop::new();
    run.tick();
    // One to wake it, two good ones, one that is not.
    run.bench.chip().takes = [4, 4, 4, 25].map(ms).into();
    run.bench.chip().practice_takes = ms(4);
    run.bench.answer_opening(Ok(()));
    let ticks = (0..10).take_while(|_| run.tick() == Drawn::Processor);
    assert_eq!(ticks.count(), 2);
    assert_eq!(run.bench.chip().practices.len(), PRACTICES + 3);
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
fn a_locked_out_chip_is_opened_again_only_when_the_user_asks() {
    let off = |reason| {
        let mut run = Loop::new();
        run.tick();
        run.bench.answer_opening(Err(OpenFailure::Final(reason)));
        run.tick();
        assert_eq!(run.slot.off_reason(), Some(reason));
        run
    };
    let mut locked = off(GpuFallbackReason::Quarantined);
    let mut software = off(GpuFallbackReason::SoftwareRenderer);
    // What the button does to a slot: the count it opened at is behind.
    locked.slot.releases = locked.slot.releases.wrapping_sub(1);
    software.slot.releases = software.slot.releases.wrapping_sub(1);
    locked.tick();
    software.tick();
    assert_eq!((locked.bench.opened(), software.bench.opened()), (2, 1));
    // Locked out again: one press is one try.
    locked
        .bench
        .answer_opening(Err(OpenFailure::Final(GpuFallbackReason::Quarantined)));
    for _ in 0..100 {
        assert_eq!(locked.tick(), Drawn::Processor);
    }
    assert_eq!(locked.bench.opened(), 2);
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
        // While the worker opens, in the middle of its round, and once that
        // is through but not looked at yet.
        for (ticks, takes) in [(None, 15), (Some(0), 15), (Some(1), 15), (Some(0), 4)] {
            let mut run = Loop::new();
            run.bench.chip().practice_takes = ms(takes);
            run.tick();
            if let Some(ticks) = ticks {
                run.bench.answer_opening(Ok(()));
                for _ in 0..ticks {
                    assert_eq!(run.tick(), Drawn::Processor);
                }
            }
            edge(&mut run);
            // The worker is told without waiting, and what it had proved is
            // void: it is not used before a round asked for after that.
            run.bench.chip().full = true;
            assert_eq!(run.tick(), Drawn::Processor);
            if ticks.is_none() {
                run.bench.chip().full = false;
                run.bench.answer_opening(Ok(()));
                run.bench.chip().full = true;
            }
            for _ in 0..5 {
                assert_eq!(run.tick(), Drawn::Processor, "{ticks:?}");
            }
            assert!(run.bench.chip().clearings.is_empty());
            let old = run.bench.chip().practices.clone();
            run.bench.chip().full = false;
            let used = (0..10).any(|_| run.tick() == Drawn::Chip);
            assert!(used, "the chip never took over");
            let chip = run.bench.chip();
            assert_eq!(chip.clearings, ["told"]);
            let new = &chip.practices[old.len()..];
            assert!(new.len() >= GOOD_PRACTICES as usize, "{new:?}");
            let last_old = old.iter().max().expect("a first round");
            assert!(new.iter().all(|generation| generation > last_old));
            assert!(chip.pictures.iter().all(|generation| generation > last_old));
        }
    }
}

/// A green screen takes the processor many frames, and a recording that starts
/// waits for pictures in time.
#[test]
fn a_slow_processor_does_not_hold_the_chip_back() {
    let mut run = Loop::new();
    run.bench.chip().practice_takes = ms(15);
    assert_eq!(run.tick_drawn_in(ms(270)), Drawn::Processor);
    // In the time of that one picture the worker opens and does its round.
    run.bench.chip().now = Some(run.now + ms(100));
    run.bench.answer_opening(Ok(()));
    run.now += ms(270) - FRAME;
    assert_eq!(run.tick_drawn_in(ms(270)), Drawn::Chip);
}

/// A look at the chip ends the two seconds, never the clock alone.
#[test]
fn time_without_practice_pictures_proves_nothing() {
    for (last, comes_back) in [(ms(4), true), (ms(150), false)] {
        let mut run = Loop::new();
        run.tick();
        run.bench.chip().takes = [4, 357].map(ms).into();
        run.bench.chip().practice_takes = ms(4);
        run.bench.answer_opening(Ok(()));
        // Slow for 0.4 s, then quick for more than a second.
        let until = run.now + ms(1_900);
        while run.now < until {
            assert_eq!(run.tick(), Drawn::Processor);
        }
        // Something is on top, and the chip is not looked at meanwhile.
        run.chrome = something_on_top();
        let until = run.now + ms(600);
        while run.now < until {
            assert_eq!(run.tick(), Drawn::Processor);
        }
        run.chrome.clear();
        run.bench.chip().takes = [last].into();
        assert_eq!(run.tick(), Drawn::Processor, "not before another look");
        let used = (0..10).any(|_| run.tick() == Drawn::Chip);
        assert_eq!(used, comes_back, "{last:?}");
    }
}

/// A camera with a green screen, all of the picture.
fn green_screen() -> Loop {
    let mut run = Loop::new();
    run.scene = test_scene_snapshot(LayoutPreset::CameraOnly, None, Some("camera-1"));
    run.scene.layout.camera_chroma_key_enabled = true;
    run.scene.layout.camera_chroma_key_color = "#00FF00".into();
    run.camera = Some(FrameStore::new(0).publish(
        1,
        CANVAS.0,
        CANVAS.1,
        PreviewCameraPixelFormat::Bgra8,
        run.now,
        vec![90; (CANVAS.0 * CANVAS.1 * 4) as usize],
    ));
    // Over half a frame, as a real one is.
    run.bench.chip().practice_takes = ms(20);
    run
}

/// That one is slow on every processor, so its first picture is not begun
/// before the chip had its chance.
#[test]
fn a_run_that_starts_with_a_green_screen_shows_nothing_until_the_chip_is_ready() {
    let mut run = green_screen();
    let since = Instant::now();
    assert_eq!(run.tick(), Drawn::Nothing);
    // It opens in 40 ms and practises for 80.
    run.bench.chip().now = Some(run.now + ms(40));
    run.bench.answer_opening(Ok(()));
    let ticks = (0..10).take_while(|_| run.tick() == Drawn::Nothing);
    assert_eq!(ticks.count(), 3);
    assert_eq!(run.bench.chip().pictures.len(), 1);

    // On a slow computer its round takes 280 ms: the pictures that come in say
    // that it is worth it.
    let mut run = green_screen();
    run.bench.chip().practice_takes = ms(70);
    assert_eq!(run.tick(), Drawn::Nothing);
    run.bench.answer_opening(Ok(()));
    let ticks = (0..20).take_while(|_| run.tick() == Drawn::Nothing);
    assert_eq!(ticks.count(), 8);
    assert_eq!(run.bench.chip().pictures.len(), 1);

    // One that hangs, before or after its first word, costs a moment, once,
    // and is the processor's then.
    for (first, limit) in [(None, FIRST_WORD), (Some(ms(70)), FIRST_ROUND)] {
        let mut run = green_screen();
        let mut nothing = Duration::ZERO;
        while run.tick_drawn_in(ms(110)) == Drawn::Nothing {
            nothing += FRAME;
            assert!(nothing < ms(1000), "{first:?}");
            if let Some(first) = first
                && run.bench.chip().practices.is_empty()
            {
                run.bench.chip().takes = [first, ms(4_000)].into();
                run.bench.answer_opening(Ok(()));
            }
        }
        assert!(nothing.abs_diff(limit) <= FRAME, "{first:?}: {nothing:?}");
        for _ in 0..20 {
            assert_eq!(run.tick_drawn_in(ms(110)), Drawn::Processor);
        }
    }
    // One the worker turns down is the processor's at once, and is not asked
    // for twice.
    let mut run = green_screen();
    run.bench.chip().rejects = true;
    assert_eq!(run.tick(), Drawn::Nothing);
    run.bench.answer_opening(Ok(()));
    for _ in 0..5 {
        assert_eq!(run.tick_drawn_in(ms(110)), Drawn::Processor);
    }
    assert_eq!(run.bench.chip().practices.len(), 1);
    // No tick ever waits: a Hide screen in that time would come too late for
    // its picture.
    assert!(since.elapsed() < ms(250), "{:?}", since.elapsed());

    // A run that goes on shows every picture when it is switched on.
    let mut run = Loop::new();
    run.tick();
    run.tick();
    let green = green_screen();
    (run.scene, run.camera) = (green.scene, green.camera);
    for _ in 0..5 {
        assert_eq!(run.tick_drawn_in(ms(110)), Drawn::Processor);
    }
}

#[test]
fn hide_screen_voids_the_round_of_a_run_that_starts() {
    let hide = |run: &mut Loop| {
        run.privacy.hidden = true;
        run.privacy.span += 1;
    };
    // While the worker opens, and once its round is through but not seen.
    for opened in [false, true] {
        let mut run = green_screen();
        run.bench.chip().practice_takes = ms(4);
        assert_eq!(run.tick(), Drawn::Nothing);
        if opened {
            run.bench.answer_opening(Ok(()));
        }
        let old = run.slot.seen().1;
        hide(&mut run);
        // Nothing the chip proved before counts. Whoever draws next draws what
        // that tick sees.
        assert_ne!(run.tick_drawn_in(ms(110)), Drawn::Chip, "{opened}");
        if !opened {
            run.bench.answer_opening(Ok(()));
        }
        let used = (0..10).any(|_| run.tick_drawn_in(ms(110)) == Drawn::Chip);
        assert!(used, "the chip never took over");
        let chip = run.bench.chip();
        assert_eq!(chip.clearings, ["told"]);
        assert!(chip.pictures.iter().all(|generation| *generation > old));
    }
}

/// How long the processor needs for a green screen is only assumed at first:
/// no reason to trust a chip that was slow.
#[test]
fn a_green_screen_that_starts_on_a_slow_chip_begins_on_the_processor() {
    for (processor, soon) in [(ms(20), false), (ms(110), true)] {
        let mut run = green_screen();
        run.bench.chip().takes = [4, 250].map(ms).into();
        run.bench.chip().practice_takes = ms(4);
        assert_eq!(run.tick_drawn_in(processor), Drawn::Nothing);
        run.bench.answer_opening(Ok(()));
        let since = run.now;
        while run.tick_drawn_in(processor) == Drawn::Nothing {}
        assert!(
            run.now - since < FIRST_ROUND,
            "no longer than it takes to see"
        );
        while run.tick_drawn_in(processor) == Drawn::Processor {
            assert!(run.now - since < PROOF * 2, "the chip never took over");
        }
        let took = run.now - since;
        assert_eq!(took < PROOF, soon, "{processor:?}: {took:?}");
    }
}

#[test]
fn a_green_screen_is_compared_with_a_time_the_processor_really_took() {
    for (chip, processor, good) in [
        (ms(150), ms(80), false),
        (ms(150), ms(220), true),
        (ms(20), ms(80), true),
    ] {
        let mut run = green_screen();
        run.bench.chip().practice_takes = chip;
        assert_eq!(run.tick(), Drawn::Nothing);
        run.bench.answer_opening(Ok(()));
        let used = (0..40).any(|_| run.tick_drawn_in(processor) == Drawn::Chip);
        assert_eq!(used, good, "chip {chip:?}, processor {processor:?}");
    }
}

#[test]
fn a_chip_that_draws_slowly_is_compared_again_for_another_scene() {
    // (a shown picture, a practice picture of the other scene, who draws it)
    for (shown, practice, drawn) in [
        (ms(60), ms(45), Drawn::Processor),
        (ms(60), ms(4), Drawn::Chip),
        (ms(20), ms(45), Drawn::Chip),
    ] {
        let mut run = Loop::on_the_chip();
        run.bench.chip().picture_takes = shown;
        run.bench.chip().practice_takes = practice;
        for _ in 0..10 {
            assert_eq!(run.tick(), Drawn::Chip, "the same scene is no reason");
        }
        run.canvas = (32, 16);
        run.bench.chip().picture_takes = ms(4);
        let compared = run.tick() != Drawn::Chip;
        assert_eq!(compared, shown > FRAME, "{shown:?}");
        let last = (0..20).map(|_| run.tick()).last();
        assert_eq!(last, Some(drawn), "{shown:?} {practice:?}");
        assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 0));
    }
}

/// The processor would draw the first picture with the green screen, and a
/// recording would stand still for it.
#[test]
fn a_slow_chip_goes_on_when_a_green_screen_is_switched_on() {
    let mut run = green_screen();
    run.scene.layout.camera_chroma_key_enabled = false;
    run.bench.chip().practice_takes = ms(4);
    assert_eq!(run.tick(), Drawn::Processor);
    run.opens_and_takes_over();
    run.bench.chip().picture_takes = ms(60);
    let practised = run.bench.chip().practices.len();
    for green_screen in [false, true] {
        run.scene.layout.camera_chroma_key_enabled = green_screen;
        for _ in 0..10 {
            assert_eq!(run.tick(), Drawn::Chip, "green screen: {green_screen}");
        }
    }
    assert_eq!(run.bench.chip().practices.len(), practised);
    // Switched off again, it is any other scene: the two are compared.
    run.scene.layout.camera_chroma_key_enabled = false;
    assert_eq!(run.tick(), Drawn::Processor);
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
    run.opens_and_takes_over();
}

/// Tick for `long`, all of it on the processor, which is quick.
#[track_caller]
fn stays_on_the_processor(run: &mut Loop, long: Duration) {
    let until = run.now + long;
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Processor);
    }
}

#[test]
fn a_chip_that_is_ready_late_stays_out_of_a_recording() {
    for records in [false, true] {
        let mut run = Loop::new();
        run.records = records;
        stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
        run.bench.answer_opening(Ok(()));
        if !records {
            assert_eq!(run.tick(), Drawn::Chip);
            continue;
        }
        stays_on_the_processor(&mut run, ms(60_000));
        // One round, and then it is left alone. It keeps no picture.
        assert_eq!(run.bench.chip().practices.len(), PRACTICES);
        assert_eq!(run.bench.chip().clearings, ["told"]);
        assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 0));
        // Without the recording it is any Preview again.
        run.records = false;
        let used = (0..10).any(|_| run.tick() == Drawn::Chip);
        assert!(used, "the chip never took over");
    }
}

#[test]
fn a_chip_that_is_ready_in_time_draws_the_whole_recording() {
    let mut run = Loop::new();
    run.records = true;
    run.tick();
    run.opens_and_takes_over();
    let until = run.now + ms(10_000);
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Chip);
    }
    // Another scene is no reason to leave it.
    run.canvas = (32, 16);
    assert_eq!(run.tick(), Drawn::Chip);
    // Nor is one that comes after a scene the chip cannot draw.
    run.chrome = something_on_top();
    stays_on_the_processor(&mut run, ms(3_000));
    run.chrome.clear();
    assert_eq!(run.tick(), Drawn::Chip);
}

/// A chip that was slow in use is compared with the processor for another
/// scene, and that may end with the chip: it was in use before.
#[test]
fn a_chip_in_use_may_return_from_a_comparison_in_a_recording() {
    let mut run = Loop::new();
    run.records = true;
    run.tick();
    run.opens_and_takes_over();
    run.bench.chip().picture_takes = ms(60);
    let until = run.now + FIRST_MOMENT * 2;
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Chip);
    }
    run.canvas = (32, 16);
    assert_eq!(run.tick(), Drawn::Processor);
    let used = (0..10).any(|_| run.tick() == Drawn::Chip);
    assert!(used, "the chip never came back");
}

/// When the first moment of a recording is, by what the run did before.
#[test]
fn the_first_moment_begins_with_the_first_question_or_the_first_picture() {
    // A Preview that draws asked long ago, and the chip is not ready.
    let mut run = Loop::new();
    stays_on_the_processor(&mut run, ms(3_000));
    run.records = true;
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));

    // The same with a chip in use: it stays.
    let mut run = Loop::on_the_chip();
    let until = run.now + ms(3_000);
    while run.now < until {
        run.records = run.now > until - ms(1_500);
        assert_eq!(run.tick(), Drawn::Chip);
    }

    // The Preview of the Electron app draws nothing and never asked.
    let mut run = Loop::new();
    for recording in 1..=2 {
        run.records = false;
        for _ in 0..90 {
            run.tick_without_a_picture();
        }
        run.records = true;
        assert_eq!(run.tick(), Drawn::Processor);
        // The first recording had a late chip. The second has its own moment.
        if recording == 1 {
            stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
            run.bench.answer_opening(Ok(()));
            stays_on_the_processor(&mut run, ms(3_000));
        } else {
            let used = (0..5).any(|_| run.tick() == Drawn::Chip);
            assert!(used, "the chip never took over");
        }
    }

    // A banner that goes after ten seconds opens no new one.
    let mut run = Loop::new();
    run.records = true;
    run.chrome = something_on_top();
    stays_on_the_processor(&mut run, ms(10_000));
    run.chrome.clear();
    stays_on_the_processor(&mut run, ms(3_000));
    assert_eq!(run.bench.opened(), 0);

    // Nor does a recording whose ticks stood still.
    let mut run = Loop::new();
    run.records = true;
    stays_on_the_processor(&mut run, ms(1_000));
    run.now += ms(5_000);
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));
}

#[test]
fn after_the_first_moment_no_worker_is_opened_for_a_plain_scene() {
    let mut run = Loop::new();
    run.records = true;
    run.bench.chip().silent = true;
    run.tick();
    run.bench.answer_opening(Ok(()));
    // It never answers: a loss, as ever, and no second try.
    run.slot.comes_back = false;
    let until = run.now + ms(60_000);
    while run.now < until {
        assert_ne!(run.tick(), Drawn::Chip);
    }
    assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 1));

    // One that was not opened in time, and one that had to be closed again.
    let mut run = Loop::new();
    run.records = true;
    run.bench.chip().rejects = true;
    run.tick();
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));
    assert!(run.slot.is_unopened());
    run.bench.chip().rejects = false;
    run.canvas = (32, 16);
    stays_on_the_processor(&mut run, ms(60_000));
    assert_eq!(run.bench.opened(), 1);
}

#[test]
fn a_green_screen_brings_the_chip_into_a_recording_at_any_time() {
    let mut run = green_screen();
    run.records = true;
    run.scene.layout.camera_chroma_key_enabled = false;
    stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));
    run.scene.layout.camera_chroma_key_enabled = true;
    let used = (0..10).any(|_| run.tick_drawn_in(ms(110)) == Drawn::Chip);
    assert!(used, "the chip never took over");
    // Once in use it stays when the green screen goes.
    run.scene.layout.camera_chroma_key_enabled = false;
    for _ in 0..90 {
        assert_eq!(run.tick(), Drawn::Chip);
    }
}

#[test]
fn a_processor_that_does_not_keep_up_brings_the_chip_into_a_recording() {
    let slow = FRAME + ms(5);
    let mut run = Loop::new();
    run.records = true;
    stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));
    let practised = run.bench.chip().practices.len();
    // Two slow pictures are anybody's fault, and so are many apart.
    for _ in 0..20 {
        for took in [slow, slow, FRAME - ms(3)] {
            assert_eq!(run.tick_drawn_in(took), Drawn::Processor);
        }
    }
    // Two of one scene and one of the next are not three either.
    for canvas in [(16, 8), (32, 16)] {
        run.canvas = canvas;
        assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
        assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
    }
    assert_eq!(run.bench.chip().practices.len(), practised);
    let ticks = (0..10).take_while(|_| run.tick_drawn_in(slow) == Drawn::Processor);
    assert!(ticks.count() < 5, "the chip never took over");

    // A slow start is over with the first moment: pictures that are quick after
    // it need no chip, also if the Preview was slow before.
    for preview in [false, true] {
        let mut run = Loop::new();
        run.records = !preview;
        for _ in 0..4 {
            assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
        }
        assert!(run.now - run.started < FIRST_MOMENT);
        stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
        run.records = true;
        run.bench.answer_opening(Ok(()));
        stays_on_the_processor(&mut run, ms(3_000));
    }

    // Nor does a need outlive the loss of the chip it was for.
    let mut run = Loop::new();
    run.records = true;
    stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
    for _ in 0..3 {
        assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
    }
    assert!(run.slot.needs_the_chip);
    run.slot.lose_the_driver(run.now);
    assert_eq!(run.rest(PAUSES[0] * 2), 0);

    // With no worker open yet, one is opened.
    let mut run = Loop::new();
    run.records = true;
    run.chrome = something_on_top();
    // Pictures of a scene the chip cannot draw say nothing.
    for _ in 0..30 {
        assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
    }
    run.chrome.clear();
    for _ in 0..3 {
        assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
        assert_eq!(run.bench.opened(), 0);
    }
    assert_eq!(run.tick_drawn_in(slow), Drawn::Processor);
    run.bench.answer_opening(Ok(()));
    assert_eq!(run.tick_drawn_in(slow), Drawn::Chip);
}

/// What the processor needs for a picture with a green screen.
const GREEN: Duration = ms(110);

/// A recording with a plain camera on the processor. The chip was not ready in
/// time, but is well: it needs 75 ms for a picture with a green screen.
fn a_plain_recording() -> Loop {
    let mut run = green_screen();
    run.records = true;
    run.scene.layout.camera_chroma_key_enabled = false;
    run.bench.chip().practice_takes = ms(20);
    stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
    run.bench.answer_opening(Ok(()));
    stays_on_the_processor(&mut run, ms(3_000));
    run.bench.chip().practice_takes = ms(75);
    run
}

/// The green screen is switched on, and the last picture stays.
fn a_held_picture() -> Loop {
    let mut run = a_plain_recording();
    run.scene.layout.camera_chroma_key_enabled = true;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Held);
    run
}

#[track_caller]
fn never_held_again(run: &mut Loop) {
    for _ in 0..60 {
        assert_ne!(run.tick_drawn_in(GREEN), Drawn::Held);
    }
}

#[test]
fn the_last_picture_stays_until_the_chip_draws_the_green_screen() {
    let mut run = a_plain_recording();
    let before = run.bench.chip().practices.len();
    run.scene.layout.camera_chroma_key_enabled = true;
    // 75 ms are three ticks; no picture of the processor's is among them.
    for _ in 0..3 {
        assert_eq!(run.tick_drawn_in(GREEN), Drawn::Held);
    }
    for _ in 0..30 {
        assert_eq!(run.tick_drawn_in(GREEN), Drawn::Chip);
    }
    assert_eq!(run.bench.chip().practices.len() - before, 1);
    assert_eq!(run.bench.opened(), 1);
}

#[test]
fn a_hold_ends_when_the_chip_is_slow_silent_or_lost() {
    // It needs longer than its proof may take: the processor draws at the end
    // of the hold, and the chip proves itself as ever.
    let mut run = a_plain_recording();
    run.bench.chip().practice_takes = ms(120);
    run.scene.layout.camera_chroma_key_enabled = true;
    let held = (0..20).take_while(|_| run.tick_drawn_in(ms(300)) == Drawn::Held);
    assert_eq!(held.count(), 4);
    never_held_again(&mut run);

    // It says nothing at all.
    let mut run = a_plain_recording();
    run.bench.chip().silent = true;
    run.scene.layout.camera_chroma_key_enabled = true;
    let since = run.now;
    while run.tick_drawn_in(GREEN) == Drawn::Held {}
    let stood = run.now - since;
    assert!(stood >= HOLD && stood < HOLD + FRAME * 2, "{stood:?}");
    never_held_again(&mut run);

    // It is lost.
    let mut run = a_held_picture();
    run.slot.lose_the_driver(run.now);
    run.slot.comes_back = false;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Fallback);
    never_held_again(&mut run);

    // It turns the scene down.
    let mut run = a_plain_recording();
    run.bench.chip().rejects = true;
    run.scene.layout.camera_chroma_key_enabled = true;
    let held = (0..20).take_while(|_| run.tick_drawn_in(GREEN) == Drawn::Held);
    assert!(held.count() <= 3);
    never_held_again(&mut run);
}

/// Hide screen is a promise: the picture from before the press must not stay
/// for one tick more, whenever the press comes.
#[test]
fn no_held_picture_outlives_a_hide_screen_press() {
    type Edge = fn(&mut Loop);
    let hide: Edge = |run| {
        run.privacy.hidden = true;
        run.privacy.span += 1;
    };
    // Pressed and shown again within one tick: only the span tells.
    let hide_and_show: Edge = |run| run.privacy.span += 1;
    let other_screen: Edge = |run| run.screen_key = SourceKey::screen("screen-2");
    let screen_gone: Edge = |run| run.screen_gone = true;
    for (name, edge) in [
        ("hide", hide),
        ("hide and show", hide_and_show),
        ("another screen", other_screen),
        ("no screen", screen_gone),
    ] {
        // In every tick of the hold. After two more the practice picture is
        // there: that tick would have brought the chip in.
        for held in 0..=2 {
            for silent in [false, true] {
                let mut run = a_plain_recording();
                run.bench.chip().silent = silent;
                run.scene.layout.camera_chroma_key_enabled = true;
                for _ in 0..=held {
                    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Held);
                }
                let old = run.slot.seen().1;
                edge(&mut run);
                assert_eq!(
                    run.tick_drawn_in(GREEN),
                    Drawn::Processor,
                    "{name}, tick {held}, silent {silent}"
                );
                never_held_again(&mut run);
                // What the chip drew before the press brings it in no more.
                let chip = run.bench.chip();
                assert!(chip.pictures.iter().all(|generation| *generation > old));
            }
        }
        // In the tick of the green screen itself.
        let mut run = a_plain_recording();
        run.scene.layout.camera_chroma_key_enabled = true;
        edge(&mut run);
        assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor, "{name}");
        never_held_again(&mut run);
    }

    // A tick drew nothing, as a Preview does between two recordings: what is
    // there now is not the picture that would be held.
    let mut run = a_plain_recording();
    run.tick_without_a_picture();
    run.scene.layout.camera_chroma_key_enabled = true;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    never_held_again(&mut run);

    // Pressed in a tick that draws nothing: the last picture is from before it
    // when the green screen comes, and is not held.
    let mut run = a_plain_recording();
    hide(&mut run);
    run.tick_without_a_picture();
    run.scene.layout.camera_chroma_key_enabled = true;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    never_held_again(&mut run);
}

#[test]
fn only_a_green_screen_and_nothing_else_holds_the_last_picture() {
    // Another picture at the same time, or while it is held.
    type Change = fn(&mut Loop);
    let mirrored: Change = |run| run.scene.layout.camera_mirror = !run.scene.layout.camera_mirror;
    let canvas: Change = |run| run.canvas = (32, 16);
    let screen_only: Change =
        |run| run.scene = test_scene_snapshot(LayoutPreset::ScreenOnly, Some("screen-1"), None);
    for change in [mirrored, canvas, screen_only] {
        let mut run = a_plain_recording();
        run.scene.layout.camera_chroma_key_enabled = true;
        change(&mut run);
        assert_ne!(run.tick_drawn_in(GREEN), Drawn::Held);
        never_held_again(&mut run);

        let mut run = a_held_picture();
        change(&mut run);
        assert_ne!(run.tick_drawn_in(GREEN), Drawn::Held);
        never_held_again(&mut run);
    }

    // It is switched off again, and on once more.
    let mut run = a_held_picture();
    for green_screen in [false, true] {
        run.scene.layout.camera_chroma_key_enabled = green_screen;
        assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    }
    never_held_again(&mut run);

    // Something is on top for one tick: that is another picture.
    let mut run = a_held_picture();
    run.chrome = something_on_top();
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    run.chrome.clear();
    never_held_again(&mut run);
    // The last picture had something on top that is gone now.
    let mut run = a_plain_recording();
    run.chrome = something_on_top();
    assert_eq!(run.tick(), Drawn::Processor);
    run.chrome.clear();
    run.scene.layout.camera_chroma_key_enabled = true;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    never_held_again(&mut run);
}

#[test]
fn a_hold_needs_a_chip_that_was_well_and_no_other_output() {
    // Separate files, or a second picture for a stream.
    let mut run = a_plain_recording();
    run.more_outputs = true;
    run.scene.layout.camera_chroma_key_enabled = true;
    assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor);
    never_held_again(&mut run);

    // A chip that has not answered yet, and one that was slow.
    for slow in [None, Some(ms(70)), Some(ms(200))] {
        let mut run = green_screen();
        run.records = true;
        run.scene.layout.camera_chroma_key_enabled = false;
        stays_on_the_processor(&mut run, FIRST_MOMENT * 2);
        if let Some(slow) = slow {
            run.bench.chip().practice_takes = slow;
            run.bench.answer_opening(Ok(()));
            stays_on_the_processor(&mut run, ms(3_000));
            run.bench.chip().practice_takes = ms(20);
        }
        run.scene.layout.camera_chroma_key_enabled = true;
        assert_eq!(run.tick_drawn_in(GREEN), Drawn::Processor, "{slow:?}");
        never_held_again(&mut run);
    }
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
        run.bench.chip().practice_takes = ms(60);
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
    // Two good ones, one that is not, and so on.
    run.bench.chip().takes = [20, 9, 9].map(ms).repeat(100).into();
    run.bench.answer_opening(Ok(()));
    let until = run.now + ms(60_000);
    while run.now < until {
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
    run.bench.chip().practice_takes = ms(700);
    run.bench.answer_opening(Ok(()));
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
    run.bench.chip().takes = [ms(700)].into();
    run.bench.chip().practice_takes = ms(4);
    let used = (0..120).any(|_| run.tick() == Drawn::Chip);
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
    let last = (0..5).map(|_| run.tick()).last();
    assert_eq!(last, Some(Drawn::Processor));
}

#[test]
fn a_worker_with_nothing_to_practise_on_forgets_what_it_drew() {
    let mut run = Loop::new();
    run.tick();
    // The last one of its round was not good, and then something is on top
    // that the chip cannot draw.
    run.bench.chip().takes = [4, 4, 4, 25].map(ms).into();
    run.bench.answer_opening(Ok(()));
    run.chrome = something_on_top();
    let until = run.now + ms(60_000);
    while run.now < until {
        assert_eq!(run.tick(), Drawn::Processor);
    }
    assert_eq!(run.bench.chip().clearings, ["told"]);
    run.chrome.clear();
    let used = (0..5).any(|_| run.tick() == Drawn::Chip);
    assert!(used, "the chip never took over");
    assert_eq!((run.bench.opened(), run.bench.chip().abandoned), (1, 0));
}

/// One tick for each of `waits`, the ms the chip is waited for if it draws.
/// How many pictures the chip and the processor drew until the chip was left.
fn drawn(run: &mut Loop, waits: &[u64], processor: Duration) -> (usize, usize) {
    let (mut chip, mut other) = (0, 0);
    for wait in waits {
        run.bench.chip().picture_takes = ms(*wait);
        match run.tick_drawn_in(processor) {
            Drawn::Chip => chip += 1,
            Drawn::Processor => other += 1,
            _ => break,
        }
    }
    (chip, other)
}

#[test]
fn a_chip_that_is_late_three_times_in_a_second_is_left() {
    // The picture after a late one is the processor's, and the third late one
    // is still shown.
    let mut run = Loop::on_the_chip();
    let waits = [4, 100, 0, 4, 67, 0, 100, 4, 4];
    assert_eq!(drawn(&mut run, &waits, ms(5)), (5, 2));
    assert!(run.slot.is_resting());
    assert_eq!(run.bench.chip().abandoned, 1);
    assert_eq!(run.tick(), Drawn::Fallback);

    // Two in a second and one after it, again and again.
    let mut run = Loop::on_the_chip();
    let mut waits = vec![100, 0, 100, 0];
    waits.extend([4; 30]);
    assert_eq!(drawn(&mut run, &waits.repeat(5), ms(5)), (32 * 5, 2 * 5));
    // Slow, but no later than two frames.
    assert_eq!(drawn(&mut run, &[66; 100], ms(5)), (100, 0));
}

/// The pictures come late, but not because of the chip: its worker gets no
/// core. The processor would only have more to do.
#[test]
fn a_quick_chip_is_not_left_on_a_busy_processor() {
    for processor in [ms(5), ms(50)] {
        let mut run = Loop::on_the_chip();
        run.bench.chip().without_a_core = ms(98);
        assert_eq!(drawn(&mut run, &[100; 600], processor), (600, 0));
    }
}

#[test]
fn a_late_chip_is_judged_by_the_scene_it_draws_now() {
    let mut run = Loop::on_the_chip();
    assert_eq!(drawn(&mut run, &[4], ms(5)), (1, 0));
    assert_eq!(run.bench.chip().may_wait, MAY_WAIT);

    // From a light scene to one the processor does not keep up with.
    run.canvas = (32, 16);
    assert_eq!(drawn(&mut run, &[4], ms(50)), (1, 0));
    assert_eq!(run.bench.chip().may_wait, COMMAND_TIMEOUT);
    assert_eq!(drawn(&mut run, &[190; 90], ms(50)), (89, 1));
    assert_eq!(run.bench.chip().may_wait, COMMAND_TIMEOUT);
    assert_eq!(drawn(&mut run, &[4], ms(50)), (1, 0));

    // And back: what was seen there does not hold here.
    run.canvas = CANVAS;
    assert_eq!(drawn(&mut run, &[100; 90], ms(5)), (3, 2));
    assert!(run.slot.is_resting());
}

/// The same camera in the same size, but the processor has more to do for it.
#[test]
fn a_camera_that_is_drawn_in_another_way_is_another_scene_to_the_processor() {
    let coloured: fn(&mut LayoutSettings) = |layout| layout.camera_look.saturation = 1.3;
    let mirrored: fn(&mut LayoutSettings) = |layout| layout.camera_mirror = !layout.camera_mirror;
    let closer: fn(&mut LayoutSettings) = |layout| layout.camera_zoom = 150;
    let plain: fn(&mut LayoutSettings) = |_| {};
    for (before, change) in [
        (plain, coloured),
        (plain, mirrored),
        (plain, closer),
        // Not copied before either.
        (mirrored, closer),
    ] {
        let mut run = green_screen();
        let camera = run.scene.selected_sources.clone().expect("the camera");
        let mut layout = run.scene.layout.clone();
        layout.camera_chroma_key_enabled = false;
        before(&mut layout);
        run.scene = test_scene_snapshot_of(camera.clone(), layout.clone());
        run.bench.chip().practice_takes = ms(4);
        assert_eq!(run.tick(), Drawn::Processor);
        run.opens_and_takes_over();
        assert_eq!(drawn(&mut run, &[4], ms(5)), (1, 0));
        assert_eq!(run.bench.chip().may_wait, MAY_WAIT);

        change(&mut layout);
        run.scene = test_scene_snapshot_of(camera, layout);
        assert_eq!(drawn(&mut run, &[4], ms(50)), (1, 0));
        assert_eq!(run.bench.chip().may_wait, COMMAND_TIMEOUT);
        assert_eq!(drawn(&mut run, &[190; 60], ms(50)), (59, 1));
    }
}

#[test]
fn a_chip_is_not_left_early_where_the_processor_is_slow() {
    // Its picture is a stop too: one in ten seconds.
    let mut slow = Loop::on_the_chip();
    assert_eq!(drawn(&mut slow, &[190; 400], ms(40)), (398, 2));
    assert_eq!(slow.bench.chip().may_wait, COMMAND_TIMEOUT);

    // Seen to be slow before the chip took over: not even one. But that may
    // have been a bad moment, so it does not hold for the whole run.
    let mut run = Loop::new();
    assert_eq!(run.tick_drawn_in(ms(40)), Drawn::Processor);
    run.opens_and_takes_over();
    assert_eq!(drawn(&mut run, &[190; 200], ms(40)), (200, 0));
    let (chip, processor) = drawn(&mut run, &[100; 200], ms(5));
    assert!((100..110).contains(&chip), "{chip}");
    assert_eq!(processor, 2);
    assert!(run.slot.is_resting());

    let mut green = green_screen();
    assert_eq!(green.tick(), Drawn::Nothing);
    green.bench.answer_opening(Ok(()));
    while green.tick() != Drawn::Chip {}
    assert_eq!(drawn(&mut green, &[190; 60], ms(5)), (60, 0));
    assert_eq!(green.bench.chip().may_wait, COMMAND_TIMEOUT);

    // The green screen goes: a plain scene is left early again.
    assert_eq!(drawn(&mut green, &[4], ms(5)), (1, 0));
    let plain = Loop::new();
    (green.scene, green.camera) = (plain.scene, None);
    assert_eq!(drawn(&mut green, &[100; 60], ms(5)), (3, 2));
}

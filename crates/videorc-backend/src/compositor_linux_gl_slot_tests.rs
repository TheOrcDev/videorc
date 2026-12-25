//! The slot with a fake worker and a clock the test sets: no graphics chip,
//! no waiting.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::tests::{screen_crop_inputs, test_scene_snapshot};
use super::super::{
    BannerDraw, CompositorSceneSnapshot, FrameStore, composite_overlays,
    render_compositor_yuv420p_frame,
};
use super::*;
use crate::linux_gl_compositor::PracticeAnswer;
use crate::protocol::LayoutPreset;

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
        if chip.fails_with.is_some() {
            return Err((GpuFallbackReason::ContextLost, None));
        }
        chip.pictures.push(request.privacy_generation);
        let mut i420 = request.output_i420;
        i420.fill(CHIP);
        Ok(GpuCompositeOutput {
            i420,
            preview_bgra: None,
            upload_us: 0,
            render_us: chip.picture_takes.as_micros() as u64,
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
    /// No picture yet.
    Nothing,
}

impl Loop {
    fn new() -> Self {
        let bench = Bench::default();
        let opening = bench.opening.clone();
        let now = Instant::now();
        let slot = LinuxGlCompositorSlot::opening_with(Arc::new(move |scene, pictures| {
            let (opened, answer) = mpsc::channel();
            let round = Some((scene, pictures));
            opening.lock().unwrap().push((opened, round));
            answer
        }));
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
            cameras: Vec::new(),
            chrome: Vec::new(),
            canvas: CANVAS,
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

    fn tick(&mut self) -> Drawn {
        self.tick_drawn_in(ms(1))
    }

    /// One tick for which the processor would need `processor`.
    fn tick_drawn_in(&mut self, processor: Duration) -> Drawn {
        self.next_tick();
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
            &mut bytes,
        );
        let drawn = match outcome {
            LinuxGlComposeOutcome::Composed(output) => {
                assert!(output.i420.iter().all(|byte| *byte == CHIP));
                return Drawn::Chip;
            }
            LinuxGlComposeOutcome::NotYet => return Drawn::Nothing,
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
            camera_frame: self.camera.as_ref(),
            ..screen_crop_inputs(&self.scene, &self.screen, width, height)
        };
        let mut alone = vec![UNTOUCHED; raw_yuv420p_len(width, height)];
        render_compositor_yuv420p_frame(inputs, &mut alone);
        let mut bytes = vec![UNTOUCHED; alone.len()];
        let outcome =
            render_linux_program(&mut self.slot, self.now, FRAME, inputs, &[], &mut bytes);
        let drawn = match outcome {
            LinuxGlComposeOutcome::Composed(_) => Drawn::Chip,
            LinuxGlComposeOutcome::NotYet => Drawn::Nothing,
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
        run.opens_and_takes_over();
        assert_eq!(run.bench.opened(), 2);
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
        run.opens_and_takes_over();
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
        let old = run.slot.seen().2;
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
        (ms(190), ms(45), Drawn::Processor),
        (ms(190), ms(4), Drawn::Chip),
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
    run.bench.chip().fails_with = Some(ChipLoss::new(ChipLimit::Picture, ms(500)));
    let (drawn, bytes, alone) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Fallback, &alone));
    run.pause();
    run.bench.chip().practice_takes = ms(15);
    run.bench.answer_opening(Ok(()));
    let (drawn, bytes, alone) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Fallback, &alone));
    let (drawn, bytes, _) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Chip, &on_the_chips));

    // A canvas above the chip's limit, known only once the request is made.
    run.canvas = (4098, 8);
    let (drawn, bytes, alone) = run.program(&banners);
    assert_eq!((drawn, &bytes), (Drawn::Processor, &alone));
}

#[test]
fn nothing_lies_on_top_of_a_picture_that_is_not_there_yet() {
    let mut run = green_screen();
    let (drawn, bytes, _) = run.program(&[banner()]);
    assert_eq!(drawn, Drawn::Nothing);
    assert!(bytes.iter().all(|byte| *byte == UNTOUCHED));
    // Nor was it the processor's: the run still waits for the chip.
    assert_eq!(run.program(&[banner()]).0, Drawn::Nothing);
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
        run.opens_and_takes_over();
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
        run.bench.chip().practice_takes = ms(15);
        run.tick();
        run.bench.answer_opening(Ok(()));
        assert_eq!(run.tick(), Drawn::Processor);
        let practised = run.bench.chip().practices.len();
        let old = *run.bench.chip().practices.last().unwrap();
        run.cameras = after;
        let used = (0..10).any(|_| run.tick() == Drawn::Chip);
        assert!(used, "{what}: the chip never took over");
        let chip = run.bench.chip();
        assert_eq!(chip.clearings, ["told"], "{what}");
        let new = &chip.practices[practised..];
        assert!(new.len() >= GOOD_PRACTICES as usize, "{what}: {new:?}");
        assert!(new.iter().all(|picture| *picture > old), "{what}");
        assert!(chip.pictures.iter().all(|picture| *picture > old), "{what}");
    }
    // A camera that has its first picture again is no reason.
    let mut run = Loop::new();
    run.cameras = vec![seen(1, true), seen(2, false)];
    run.tick();
    run.opens_and_takes_over();
    run.cameras = both;
    assert_eq!(run.tick(), Drawn::Chip);
    assert!(run.bench.chip().clearings.is_empty());
}

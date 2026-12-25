//! W211 step 0 (engine plan 6): what one picture of the green screen costs on
//! the processor, step by step, and what the one-thread steps cost with their
//! rows spread over the pool. Never merged: it decides whether plan 6 is built.
//!
//! `cargo run --release -p videorc-backend -- --green-screen-timing`: the
//! program as users get it. The engine's tests do not build in release, and
//! debug assertions would put checks into the loops timed here.
use std::cell::{Cell, RefCell};

use super::*;

/// The steps that run on one thread today.
const ONE_THREAD_STEPS: [&str; 3] = ["specks", "spill", "matte"];
const STEPS: [&str; 8] = [
    "judged",
    "pass 1",
    "specks",
    "spill",
    "matte",
    "pass 2",
    "memory back",
    "blend",
];
const ROUNDS: usize = 100;
/// A picture at 30 a second.
const BUDGET_MS: f64 = 33.0;

type Laps = Vec<(&'static str, f64)>;

thread_local! {
    static LAPS: RefCell<Option<(Instant, Laps)>> = const { RefCell::new(None) };
    static ON_POOL: Cell<bool> = const { Cell::new(false) };
}

/// The steps run one after the other on the thread that keys, so its own
/// clock is enough.
pub(super) fn start() {
    LAPS.set(Some((Instant::now(), Vec::with_capacity(STEPS.len()))));
}

pub(super) fn lap(step: &'static str) {
    LAPS.with_borrow_mut(|laps| {
        if let Some((since, laps)) = laps {
            laps.push((step, since.elapsed().as_secs_f64() * 1000.0));
            *since = Instant::now();
        }
    });
}

/// Whether the thread that keys tries the candidate.
pub(super) fn on_pool() -> bool {
    ON_POOL.get()
}

/// One value out of a hundred rounds.
fn at_share(mut values: Vec<f64>, share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * share).round() as usize]
}

fn median(values: Vec<f64>) -> f64 {
    at_share(values, 0.5)
}

struct Runs {
    whole: Vec<f64>,
    laps: Vec<Laps>,
}

impl Runs {
    fn new() -> Self {
        Self {
            whole: Vec::new(),
            laps: Vec::new(),
        }
    }

    fn step(&self, step: &str) -> f64 {
        median(
            self.laps
                .iter()
                .map(|laps| {
                    laps.iter()
                        .find(|(name, _)| *name == step)
                        .unwrap_or_else(|| panic!("no step {step} in {laps:?}"))
                        .1
                })
                .collect(),
        )
    }
}

/// The camera of `screen_camera_chroma_key_matches_cpu_i420`: a person's
/// block of skin colour in front of a lit blue screen.
fn camera_picture(width: usize, height: usize) -> Vec<u8> {
    let mut pixels = vec![0u8; width * height * 4];
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let person = (width * 5 / 16..width * 11 / 16).contains(&x) && y >= height * 220 / 1080;
            *pixel = if person {
                [55, 125, 200, 255]
            } else {
                [235, 25, 15, 255]
            };
        }
    }
    pixels
}

/// The new memory one 1080p picture asks for, in the order it does: the
/// judged colours, pass 1, the matte, the result.
fn picture_memory(texels: usize) -> [usize; 14] {
    [
        6, 6, // judged: across, sums
        16, 4, 8, // pass 1: colour, luma, chroma
        8, 8, 16, 16, 16, 8, 8, 8,  // matte: means, chroma, stats, two passes, fit, two passes
        16, // result
    ]
    .map(|bytes| bytes * texels)
}

/// Milliseconds to ask for that memory, touch every page once and give it
/// back: what reusing it could save at most.
fn fresh_memory_ms(texels: usize, spread: bool) -> f64 {
    let started = Instant::now();
    let held = picture_memory(texels).map(|bytes| {
        let mut memory = vec![0u8; bytes];
        let touch = |part: &mut [u8]| {
            for byte in part.iter_mut().step_by(4096) {
                *byte = 1;
            }
        };
        if spread {
            memory.par_chunks_mut(1 << 20).for_each(touch);
        } else {
            memory.chunks_mut(1 << 20).for_each(touch);
        }
        memory
    });
    std::hint::black_box(&held);
    drop(held);
    started.elapsed().as_secs_f64() * 1000.0
}

pub(crate) fn run() {
    let (width, height) = (1920_u32, 1080_u32);
    let mut layout = crate::protocol::default_layout_settings();
    layout.camera_chroma_key_enabled = true;
    layout.camera_chroma_key_color = "#0000FF".to_string();
    layout.camera_chroma_key_similarity_pct = 40;
    layout.camera_chroma_key_smoothness_pct = 8;
    layout.camera_chroma_key_spill_pct = 25;
    layout.camera_chroma_key_edges = crate::protocol::CameraKeyEdges {
        left_pct: 5,
        top_pct: 0,
        right_pct: 5,
        bottom_pct: 0,
    };
    layout.camera_mirror = true;
    layout.camera_look.brightness = 0.04;
    layout.camera_look.contrast = 1.1;
    layout.camera_look.saturation = 0.85;
    let options = scene_blit_options(&SceneSourceKind::Camera, &layout, SceneCrop::none());
    let spec = options.chroma_key.expect("the camera is keyed");

    let pixels = camera_picture(width as usize, height as usize);
    let source = RgbaSource {
        bytes: &pixels,
        width,
        height,
        format: SourcePixelFormat::Bgra,
    };
    let rect = SignedPixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let fit = source_fit(
        width,
        height,
        rect,
        options.contain,
        options.crop,
        options.pan,
    )
    .expect("the camera fits the canvas");
    let draw = |dest: &mut [u8]| {
        blit_keyed_rgba_to_yuv420p(
            &source,
            &spec,
            dest,
            (width as usize, height as usize),
            &fit,
            options,
            (0, 0, width as usize, height as usize),
        );
    };

    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    println!(
        "GREEN SCREEN machine: {} {}, {cores} cores, debug assertions {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(debug_assertions)
    );
    let threads = std::env::var("VIDEORC_GREEN_SCREEN_THREADS").unwrap_or_else(|_| "4".into());
    for threads in threads.split(',') {
        let threads: usize = threads.trim().parse().expect("a number of threads");
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let (today, candidate, fresh_one, fresh_all) = pool.install(|| {
            let (mut today, mut candidate) = (Runs::new(), Runs::new());
            let (mut fresh_one, mut fresh_all) = (Vec::new(), Vec::new());
            let mut pictures = [(); 2].map(|()| vec![0u8; raw_yuv420p_len(width, height)]);
            for round in 0..ROUNDS + 5 {
                // Turn about, and each one first every second round: the
                // machine's own load hits both alike.
                for turn in 0..2 {
                    let on_pool = (round + turn) % 2 == 1;
                    ON_POOL.set(on_pool);
                    let dest = &mut pictures[usize::from(on_pool)];
                    dest.fill(0x80);
                    let started = Instant::now();
                    draw(dest);
                    let whole = started.elapsed().as_secs_f64() * 1000.0;
                    ON_POOL.set(false);
                    let (_, laps) = LAPS.take().expect("the steps were timed");
                    if round >= 5 {
                        let runs = if on_pool { &mut candidate } else { &mut today };
                        runs.whole.push(whole);
                        runs.laps.push(laps);
                    }
                }
                assert!(
                    pictures[0] == pictures[1],
                    "the candidate drew another picture"
                );
                if round % 10 == 0 {
                    let texels = width as usize * height as usize;
                    fresh_one.push(fresh_memory_ms(texels, false));
                    fresh_all.push(fresh_memory_ms(texels, true));
                }
            }
            (today, candidate, fresh_one, fresh_all)
        });

        let name = |what: &str| format!("GREEN SCREEN {threads} threads, {what}");
        for step in STEPS {
            println!(
                "{}: today {:.2} ms, candidate {:.2} ms",
                name(step),
                today.step(step),
                candidate.step(step)
            );
        }
        let whole = median(today.whole.clone());
        println!(
            "{}: today {whole:.2} ms (95 of 100 under {:.2}), candidate {:.2} ms (95 of 100 under {:.2})",
            name("whole draw"),
            at_share(today.whole.clone(), 0.95),
            median(candidate.whole.clone()),
            at_share(candidate.whole.clone(), 0.95),
        );
        println!(
            "{}: one thread {:.2} ms, all threads {:.2} ms",
            name("300 MB of new memory alone"),
            median(fresh_one),
            median(fresh_all)
        );
        let one_thread: f64 = ONE_THREAD_STEPS.iter().map(|step| today.step(step)).sum();
        let share = one_thread / whole;
        println!(
            "{}: one-thread steps {one_thread:.2} ms, {:.0} % of the draw; {}",
            name("stop rule"),
            share * 100.0,
            if whole > BUDGET_MS && share >= 1.0 / 3.0 {
                "GO"
            } else {
                "STOP"
            }
        );
    }
}

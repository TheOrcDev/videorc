//! W211, engine plan 6: one picture of the green screen on the processor, step
//! by step, as it was (`today`) and with plan 6's steps 1 to 4 (`candidate`),
//! turn about in one run. Never merged.
//!
//! `cargo run --release -p videorc-backend -- --green-screen-timing`: the
//! program as users get it. The engine's tests do not build in release, and
//! debug assertions would put checks into the loops timed here.
use std::cell::{Cell, RefCell};

use super::*;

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
/// Step 0's runs of 100 agreed within 1.5 %, so 30 are enough here.
const ROUNDS: usize = 30;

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

/// Whether the thread that draws takes the new code.
pub(super) fn on_pool() -> bool {
    ON_POOL.get()
}

/// The value this share of the rounds stays under.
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
/// block of skin colour in front of a lit blue screen. `noise` moves every
/// channel of every pixel by up to that much, as a camera's sensor does.
fn camera_picture(width: usize, height: usize, noise: i32) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    let mut wobble = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state % (2 * noise as u32 + 1)) as i32 - noise
    };
    let mut pixels = vec![0u8; width * height * 4];
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let person = (width * 5 / 16..width * 11 / 16).contains(&x) && y >= height * 220 / 1080;
            *pixel = if person {
                [55, 125, 200, 255]
            } else {
                [235, 25, 15, 255]
            };
            if noise > 0 {
                for channel in &mut pixel[..3] {
                    *channel = (i32::from(*channel) + wobble()).clamp(0, 255) as u8;
                }
            }
        }
    }
    pixels
}

pub(crate) fn run() {
    println!(
        "GREEN SCREEN machine: {} {}, {} cores, debug assertions {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(1, |cores| cores.get()),
        cfg!(debug_assertions)
    );
    // Step 0's flat picture, and the same with a camera's noise: more colours
    // land near the key's limits there.
    measure("flat", 0);
    measure("noisy", 12);
}

fn measure(picture: &str, noise: i32) {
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

    let pixels = camera_picture(width as usize, height as usize, noise);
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

    let threads = std::env::var("VIDEORC_GREEN_SCREEN_THREADS").unwrap_or_else(|_| "4".into());
    for threads in threads.split(',') {
        let threads: usize = threads.trim().parse().expect("a number of threads");
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let (today, candidate) = pool.install(|| {
            let (mut today, mut candidate) = (Runs::new(), Runs::new());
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
                    "the new code drew another picture"
                );
            }
            (today, candidate)
        });

        let name = |what: &str| format!("GREEN SCREEN {picture} {threads} threads, {what}");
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
            "{}: today {whole:.2} ms (95 % under {:.2}), candidate {:.2} ms (95 % under {:.2})",
            name("whole draw"),
            at_share(today.whole.clone(), 0.95),
            median(candidate.whole.clone()),
            at_share(candidate.whole.clone(), 0.95),
        );
    }
}

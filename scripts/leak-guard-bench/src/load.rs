//! Time, processor and memory: a full page, a few changed rows, ten seconds
//! of typing, ten seconds of scrolling without a stop.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::reader::{Engine, Mode, Picture};
use crate::usage;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Load {
    pub system: String,
    pub cores: usize,
    pub rows: Vec<Timed>,
    pub runs: Vec<Run>,
    pub compare: Vec<(String, f64)>,
}

/// Reads of one kind, in ms: what the clock said and what processors did.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timed {
    pub mode: String,
    pub what: String,
    pub reads: usize,
    pub first: f64,
    pub typical: f64,
    pub p95: f64,
    pub worst: f64,
    pub cpu: f64,
}

/// A stretch of use: processor cores busy on average, reads a second, MiB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub mode: String,
    pub what: String,
    pub cores: f64,
    pub reads_a_second: f64,
    pub before: f64,
    pub warm: f64,
    pub most: f64,
    pub after: f64,
}

const STRETCH: Duration = Duration::from_secs(10);
/// A few changed rows: three lines of 14 px code.
const FEW_ROWS: u32 = 66;

fn timed(engine: &mut Engine, mode: Mode, what: &str, pictures: &[Picture], reads: usize) -> Timed {
    let ready: Vec<_> = pictures.iter().map(Engine::ready).collect();
    let (mut took, mut cpu) = (Vec::new(), Vec::new());
    for index in 0..reads {
        let (started, before) = (Instant::now(), usage::cpu());
        let _ = std::hint::black_box(engine.read(&ready[index % ready.len()]));
        took.push(started.elapsed().as_secs_f64() * 1e3);
        cpu.push((usage::cpu() - before).as_secs_f64() * 1e3);
    }
    let first = took[0];
    took.sort_by(f64::total_cmp);
    let at =
        |part: f64| took[((took.len() as f64 * part).ceil() as usize).clamp(1, took.len()) - 1];
    Timed {
        mode: mode.name().into(),
        what: what.into(),
        reads,
        first,
        typical: at(0.5),
        p95: at(0.95),
        worst: at(1.0),
        cpu: cpu.iter().sum::<f64>() / cpu.len() as f64,
    }
}

/// Reads `next` at most `a_second` times a second for [`STRETCH`].
fn stretch(
    mode: Mode,
    what: &str,
    a_second: f64,
    mut next: impl FnMut(usize, Duration) -> Picture,
) -> Run {
    let before = usage::memory();
    let mut engine = Engine::new(mode);
    engine.warm();
    let warm = usage::memory();
    let (started, mut most, mut reads) = (Instant::now(), warm, 0_usize);
    // Making the picture is the tool's work, not the reader's.
    let mut ours = Duration::ZERO;
    let cpu = usage::cpu();
    while started.elapsed() < STRETCH {
        let own = usage::cpu();
        let ready = Engine::ready(&next(reads, started.elapsed()));
        ours += usage::cpu() - own;
        let _ = std::hint::black_box(engine.read(&ready));
        reads += 1;
        most = most.max(usage::memory());
        let due = Duration::from_secs_f64(reads as f64 / a_second);
        std::thread::sleep(due.saturating_sub(started.elapsed()));
    }
    let wall = started.elapsed().as_secs_f64();
    let cores = (usage::cpu() - cpu).saturating_sub(ours).as_secs_f64() / wall;
    // Nothing to let go where there is no built-in reader.
    #[allow(clippy::drop_non_drop)]
    drop(engine);
    std::thread::sleep(Duration::from_millis(500));
    Run {
        mode: mode.name().into(),
        what: what.into(),
        cores,
        reads_a_second: reads as f64 / wall,
        before,
        warm,
        most,
        after: usage::memory(),
    }
}

/// Which 64×16 tiles changed, on one core: what every picture costs when the
/// system does not say what changed.
fn compare(a: &Picture, b: &Picture) -> usize {
    let (row, h) = (a.width as usize * 4, a.height as usize);
    let mut changed = 0;
    for top in (0..h).step_by(16) {
        for left in (0..row).step_by(256) {
            let right = (left + 256).min(row);
            changed += usize::from((top..(top + 16).min(h)).any(|y| {
                a.bgra[y * row + left..y * row + right] != b.bgra[y * row + left..y * row + right]
            }));
        }
    }
    changed
}

/// Each reader in a process of its own, so one's memory is not in the other's.
pub fn all(shots: &Path, out: &Path) {
    let mut load = Load::default();
    for mode in Mode::HERE {
        let part = out.with_extension(mode.name());
        let us = std::env::current_exe().expect("this program");
        let done = std::process::Command::new(us)
            .arg("load")
            .args([shots, &part])
            .arg(mode.name())
            .status();
        assert!(
            done.is_ok_and(|status| status.success()),
            "{} did not finish",
            mode.name()
        );
        let of: Load = serde_json::from_str(&std::fs::read_to_string(&part).expect("its numbers"))
            .expect("json");
        std::fs::remove_file(&part).expect("its file");
        load = Load {
            rows: [load.rows, of.rows].concat(),
            runs: [load.runs, of.runs].concat(),
            ..of
        };
    }
    std::fs::write(out, serde_json::to_string_pretty(&load).expect("json")).expect("the load file");
}

pub fn one(shots: &Path, out: &Path, only: &str) {
    let open = |name: &str| Picture::open(&shots.join("load").join(format!("{name}.png")));
    let pages: Vec<(&str, Picture)> = vec![
        ("a full editor page, 1080p", open("editor-1080")),
        ("a full editor page, 1440p", open("editor-1440")),
        ("a full editor page, 4K at 200 %", open("editor-4k")),
        ("a page full of small text, 1080p", open("dense-1080")),
        ("a terminal, 1080p", open("terminal-1080")),
    ];
    let tall = open("scroll");
    let mut load = Load {
        system: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        cores: std::thread::available_parallelism().map_or(0, usize::from),
        ..Load::default()
    };
    for mode in Mode::HERE.iter().filter(|mode| mode.name() == only) {
        // Slow modes get fewer reads, so the whole run stays in minutes.
        let slow = *mode == Mode::Accurate;
        // First, so that memory "before" is before any read.
        let editor = &pages[0].1;
        load.runs.push(stretch(
            *mode,
            "typing, 4 small reads a second",
            4.0,
            |i, _| editor.rows(100 + (i as u32 % 12) * 70, FEW_ROWS),
        ));
        // A steady scroll: 1500 px a second, back to the top at the end.
        load.runs.push(stretch(
            *mode,
            "scrolling without a stop, at most 10 reads a second",
            10.0,
            |_, at| {
                tall.rows(
                    (at.as_secs_f64() * 1500.0) as u32 % (tall.height - 1080),
                    1080,
                )
            },
        ));
        let mut engine = Engine::new(*mode);
        let started = Instant::now();
        engine.warm();
        eprintln!(
            "{}: warmed in {:.0} ms",
            mode.name(),
            started.elapsed().as_secs_f64() * 1e3
        );
        for (what, page) in &pages {
            load.rows.push(timed(
                &mut engine,
                *mode,
                what,
                std::slice::from_ref(page),
                if slow { 20 } else { 60 },
            ));
        }
        for (size, page) in [("1080p", &pages[0].1), ("4K", &pages[2].1)] {
            let rows = FEW_ROWS * if size == "4K" { 2 } else { 1 };
            let strips: Vec<_> = (0..12).map(|i| page.rows(100 + i * 70, rows)).collect();
            load.rows.push(timed(
                &mut engine,
                *mode,
                &format!("a few changed rows, {size}"),
                &strips,
                if slow { 60 } else { 200 },
            ));
        }
    }
    for (what, page) in &pages[..3] {
        let mut other = page.clone();
        other.bgra[page.bgra.len() / 2] ^= 1;
        let mut took: Vec<f64> = (0..60)
            .map(|_| {
                let started = Instant::now();
                assert_eq!(std::hint::black_box(compare(page, &other)), 1);
                started.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        took.sort_by(f64::total_cmp);
        load.compare.push((what.to_string(), took[30]));
    }
    std::fs::write(out, serde_json::to_string_pretty(&load).expect("json")).expect("the load file");
}

//! Time, processor and memory: a full page, a few changed rows, ten seconds
//! of typing, ten seconds of scrolling without a stop. Each in a process of its
//! own, so that nothing is warm or loaded from the one before. A read that
//! fails, or finds no words, ends the run: a reader that does nothing is fast.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::reader::{Engine, Mode, Picture};
use crate::usage;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Load {
    pub rows: Vec<Timed>,
    pub runs: Vec<Run>,
    pub compare: Vec<(String, f64)>,
    pub warm: Vec<(String, f64)>,
    pub note: String,
}

/// Reads of one kind, in ms: what the clock said and what processors did.
#[derive(Debug, Serialize, Deserialize)]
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
#[derive(Debug, Serialize, Deserialize)]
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

pub const FEW_1080: &str = "a few changed rows, 1080p";
pub const PAGE_1080: &str = "a full editor page, 1080p";
pub const PAGE_1440: &str = "a full editor page, 1440p";
pub const TYPING: &str = "typing, 4 small reads a second";
pub const SCROLLING: &str = "scrolling without a stop, at most 10 reads a second";

const STRETCH: Duration = Duration::from_secs(10);
/// A few changed rows: three lines of 14 px code.
const FEW_ROWS: u32 = 66;
/// How many different pictures a kind of read goes through.
const DIFFERENT: u32 = 12;

fn must_read(engine: &mut Engine, ready: &crate::reader::Ready, what: &str) {
    let parts = engine
        .read(ready)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert!(
        parts.iter().flatten().any(|line| !line.words.is_empty()),
        "{what}: no words were read"
    );
}

/// `making`: the reader gets a piece the app must first cut out of the
/// capture's buffer, so making it is part of the read. A whole picture comes
/// from the capture ready to read.
fn timed(
    engine: &mut Engine,
    mode: Mode,
    what: &str,
    pictures: &[Picture],
    reads: usize,
    making: bool,
) -> Timed {
    let (mut took, mut cpu) = (Vec::new(), Vec::new());
    for index in 0..reads {
        let picture = &pictures[index % pictures.len()];
        let early = (!making).then(|| Engine::ready(picture));
        let (started, before) = (Instant::now(), usage::cpu());
        let ready = early.unwrap_or_else(|| Engine::ready(picture));
        must_read(engine, &ready, what);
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
    making: bool,
    next: impl Fn(usize, Duration) -> Picture,
) -> Run {
    let before = usage::memory();
    let mut engine = Engine::new(mode);
    engine.warm();
    let warm = usage::memory();
    let (started, mut most, mut reads) = (Instant::now(), warm, 0_usize);
    let (cpu, mut ours) = (usage::cpu(), Duration::ZERO);
    while started.elapsed() < STRETCH {
        let own = usage::cpu();
        let picture = next(reads, started.elapsed());
        let early = (!making).then(|| Engine::ready(&picture));
        ours += usage::cpu() - own;
        let ready = early.unwrap_or_else(|| Engine::ready(&picture));
        must_read(&mut engine, &ready, what);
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

/// Every kind of load in every mode, each in a process of its own.
pub fn all(shots: &Path, out: &Path) {
    let mut load = Load::default();
    let mut child = |mode: &str, what: &str| {
        let part = out.with_extension("part");
        let us = std::env::current_exe().expect("this program");
        let done = std::process::Command::new(us)
            .arg("load")
            .args([shots, &part])
            .args([mode, what])
            .status();
        assert!(
            done.is_ok_and(|status| status.success()),
            "{mode} {what} did not finish"
        );
        let mut of: Load =
            serde_json::from_str(&std::fs::read_to_string(&part).expect("its numbers"))
                .expect("json");
        std::fs::remove_file(&part).expect("its file");
        load.rows.append(&mut of.rows);
        load.runs.append(&mut of.runs);
        load.compare.append(&mut of.compare);
        load.warm.append(&mut of.warm);
    };
    for mode in Mode::HERE {
        for what in ["reads", "typing", "scrolling"] {
            child(mode.name(), what);
        }
    }
    child("-", "compare");
    load.note = crate::reader::note();
    std::fs::write(out, serde_json::to_string_pretty(&load).expect("json")).expect("the load file");
}

pub fn one(shots: &Path, out: &Path, mode: &str, what: &str) {
    let open = |name: &str| Picture::open(&shots.join("load").join(format!("{name}.png")));
    let mut load = Load::default();
    let mode = Mode::HERE.iter().copied().find(|m| m.name() == mode);
    match (what, mode) {
        ("reads", Some(mode)) => reads(&mut load, mode, open),
        ("typing", Some(mode)) => {
            let editor = open("editor-1080");
            load.runs.push(stretch(mode, TYPING, 4.0, true, |i, _| {
                editor.rows(20 + (i as u32 % DIFFERENT) * 78, FEW_ROWS)
            }));
        }
        ("scrolling", Some(mode)) => {
            // 1500 px a second, back to the top at the end.
            let tall = open("scroll");
            load.runs
                .push(stretch(mode, SCROLLING, 10.0, false, |_, at| {
                    tall.rows(
                        (at.as_secs_f64() * 1500.0) as u32 % (tall.height - 1080),
                        1080,
                    )
                }));
        }
        ("compare", _) => {
            for (what, name) in [
                ("1080p", "editor-1080"),
                ("1440p", "editor-1440"),
                ("4K", "editor-4k"),
            ] {
                let page = open(name);
                let mut other = page.clone();
                other.bgra[page.bgra.len() / 2] ^= 1;
                let mut took: Vec<f64> = (0..60)
                    .map(|_| {
                        let started = Instant::now();
                        assert_eq!(std::hint::black_box(compare(&page, &other)), 1);
                        started.elapsed().as_secs_f64() * 1e3
                    })
                    .collect();
                took.sort_by(f64::total_cmp);
                load.compare.push((what.to_string(), took[30]));
            }
        }
        _ => panic!("no such load here"),
    }
    std::fs::write(out, serde_json::to_string(&load).expect("json")).expect("the load file");
}

fn reads(load: &mut Load, mode: Mode, open: impl Fn(&str) -> Picture) {
    let mut engine = Engine::new(mode);
    let started = Instant::now();
    engine.warm();
    load.warm
        .push((mode.name().into(), started.elapsed().as_secs_f64() * 1e3));
    // The slow level gets fewer reads, so the whole run stays in minutes.
    let slow = mode == Mode::Accurate;
    for (what, name) in [
        (PAGE_1080, "editor-1080"),
        (PAGE_1440, "editor-1440"),
        ("a full editor page, 4K at 200 %", "editor-4k"),
        ("a page full of small text, 1080p", "dense-1080"),
        ("a terminal, 1080p", "terminal-1080"),
    ] {
        let page = open(name);
        let pages: Vec<Picture> = (0..DIFFERENT).map(|i| page.rolled(i * 63)).collect();
        load.rows.push(timed(
            &mut engine,
            mode,
            what,
            &pages,
            if slow { 24 } else { 60 },
            false,
        ));
    }
    for (what, name, scale) in [
        (FEW_1080, "editor-1080", 1),
        ("a few changed rows, 4K", "editor-4k", 2),
    ] {
        let page = open(name);
        let strips: Vec<Picture> = (0..DIFFERENT)
            .map(|i| page.rows((20 + i * 78) * scale, FEW_ROWS * scale))
            .collect();
        load.rows.push(timed(
            &mut engine,
            mode,
            what,
            &strips,
            if slow { 60 } else { 200 },
            true,
        ));
    }
}

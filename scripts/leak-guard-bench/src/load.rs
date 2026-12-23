//! Time, processor and memory: a full page, a few changed rows, ten seconds
//! of typing, ten seconds of scrolling without a stop. Each in a process of its
//! own, so that nothing is warm or loaded from the one before. Every picture is
//! full of text. A read that fails or finds no words is counted, its time is
//! left out, and what it belongs to can't pass: a reader that does nothing is
//! fast.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::reader::{Engine, Mode, Parts, Picture};
use crate::usage;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Load {
    pub rows: Vec<Timed>,
    pub runs: Vec<Run>,
    pub pieces: Vec<Piece>,
    pub compare: Vec<(String, f64)>,
    pub warm: Vec<(String, f64)>,
    pub note: String,
}

/// Reads that brought nothing back, although there was text.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Nothing {
    /// No error, and no words.
    pub empty: usize,
    pub failed: usize,
    /// How many of both found words when the same picture was read once more.
    pub second_try: usize,
    /// Which pictures, and what the reader said.
    pub which: Vec<String>,
}

impl Nothing {
    pub fn reads(&self) -> usize {
        self.empty + self.failed
    }
}

/// Reads of one kind, in ms: what the clock said and what processors did.
/// The times are those of the reads that found words; 0 when none did.
#[derive(Debug, Serialize, Deserialize)]
pub struct Timed {
    pub mode: String,
    pub what: String,
    pub reads: usize,
    pub nothing: Nothing,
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
    pub reads: usize,
    pub nothing: Nothing,
    pub reads_a_second: f64,
    pub before: f64,
    pub warm: f64,
    pub most: f64,
    pub after: f64,
}

/// The same changed rows, read with more or less of the screen around them.
#[derive(Debug, Serialize, Deserialize)]
pub struct Piece {
    pub mode: String,
    /// Rows of the piece that is read, in pixels.
    pub height: u32,
    pub reads: usize,
    pub nothing: Nothing,
    /// Letters found in the changed rows themselves, in all reads.
    pub letters: usize,
    pub typical: f64,
    pub p95: f64,
}

pub const FEW_1080: &str = "a few changed rows, 1080p";
pub const PAGE_1080: &str = "a full editor page, 1080p";
pub const PAGE_1440: &str = "a full editor page, 1440p";
pub const TYPING: &str = "typing, 4 small reads a second, rows read: ";
pub const SCROLLING: &str = "scrolling without a stop, at most 10 reads a second";

const STRETCH: Duration = Duration::from_secs(10);
/// A few changed rows: three lines of 14 px code.
const FEW_ROWS: u32 = 66;
/// How many different pictures a kind of read goes through.
const DIFFERENT: u32 = 12;
/// A kind of read stops here once every picture was read, however few that is.
const ENOUGH: Duration = Duration::from_secs(45);
/// The pieces tried around a few changed rows; the last is half a screen.
const PIECES: [u32; 4] = [FEW_ROWS, 132, 264, 528];
/// A line this close to the edge of the changed rows may be cut in half there,
/// so its letters are not counted.
const CUT: f64 = 12.0;

/// Why a read brought nothing back, or nothing when it found words.
fn trouble(read: &Result<Parts, String>) -> Option<&str> {
    match read {
        Ok(parts) if crate::reader::found_words(parts) => None,
        Ok(_) => Some("no words"),
        Err(why) => Some(why),
    }
}

impl Nothing {
    fn add(&mut self, read: &Result<Parts, String>, picture: usize) -> bool {
        let Some(why) = trouble(read) else {
            return false;
        };
        if read.is_ok() {
            self.empty += 1;
        } else {
            self.failed += 1;
        }
        let which = format!("picture {picture}: {why}");
        if !self.which.contains(&which) && self.which.len() < DIFFERENT as usize {
            self.which.push(which);
        }
        true
    }
}

/// The value that `part` of the sorted times are within; 0 for none.
fn at(took: &[f64], part: f64) -> f64 {
    let index = ((took.len() as f64 * part).ceil() as usize).clamp(1, took.len().max(1)) - 1;
    took.get(index).copied().unwrap_or(0.0)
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
    let (mut took, mut cpu, mut nothing) = (Vec::new(), Vec::new(), Nothing::default());
    let (begun, mut done) = (Instant::now(), 0);
    while done < reads && (done < pictures.len() || begun.elapsed() < ENOUGH) {
        let index = done % pictures.len();
        let picture = &pictures[index];
        done += 1;
        let early = (!making).then(|| Engine::ready(picture));
        let (started, before) = (Instant::now(), usage::cpu());
        let ready = early.unwrap_or_else(|| Engine::ready(picture));
        let read = engine.read(&ready);
        let (ms, busy) = (started.elapsed(), usage::cpu() - before);
        if nothing.add(&read, index) {
            nothing.second_try += usize::from(trouble(&engine.read(&ready)).is_none());
            continue;
        }
        took.push(ms.as_secs_f64() * 1e3);
        cpu.push(busy.as_secs_f64() * 1e3);
    }
    let first = took.first().copied().unwrap_or(0.0);
    took.sort_by(f64::total_cmp);
    Timed {
        mode: mode.name().into(),
        what: what.into(),
        reads: done,
        nothing,
        first,
        typical: at(&took, 0.5),
        p95: at(&took, 0.95),
        worst: at(&took, 1.0),
        cpu: cpu.iter().sum::<f64>() / cpu.len().max(1) as f64,
    }
}

/// Reads `next`, a picture and its number, at most `a_second` times a second for
/// [`STRETCH`].
fn stretch(
    mode: Mode,
    what: &str,
    a_second: f64,
    making: bool,
    next: impl Fn(usize, Duration) -> (usize, Picture),
) -> Run {
    let before = usage::memory();
    let mut engine = Engine::new(mode);
    engine.warm();
    let warm = usage::memory();
    let (started, mut most, mut reads) = (Instant::now(), warm, 0_usize);
    let (cpu, mut ours) = (usage::cpu(), Duration::ZERO);
    let mut nothing = Nothing::default();
    while started.elapsed() < STRETCH {
        let own = usage::cpu();
        let (which, picture) = next(reads, started.elapsed());
        let early = (!making).then(|| Engine::ready(&picture));
        ours += usage::cpu() - own;
        let ready = early.unwrap_or_else(|| Engine::ready(&picture));
        nothing.add(&engine.read(&ready), which);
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
        reads,
        nothing,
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
        load.pieces.append(&mut of.pieces);
        load.compare.append(&mut of.compare);
        load.warm.append(&mut of.warm);
    };
    for mode in Mode::HERE {
        for what in ["reads", "pieces", "scrolling"] {
            child(mode.name(), what);
        }
        for height in PIECES {
            child(mode.name(), &format!("typing-{height}"));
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
        ("pieces", Some(mode)) => pieces(&mut load, mode, &open("editor-1080")),
        (typing, Some(mode)) if typing.starts_with("typing-") => {
            let height = &typing["typing-".len()..];
            let editor = open("editor-1080");
            let what = format!("{TYPING}{height}");
            let height = height.parse().expect("the piece's rows");
            load.runs.push(stretch(mode, &what, 4.0, true, |i, _| {
                let index = i % DIFFERENT as usize;
                (index, piece(&editor, index as u32, height).0)
            }));
        }
        ("scrolling", Some(mode)) => {
            // 1500 px a second, back to the top at the end.
            let tall = open("scroll");
            load.runs
                .push(stretch(mode, SCROLLING, 10.0, false, |_, at| {
                    let top = (at.as_secs_f64() * 1500.0) as u32 % (tall.height - 1080);
                    (top as usize, tall.rows(top, 1080))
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
    // The slow level gets fewer reads, and only of what the stop rule asks,
    // so the whole run stays in minutes.
    let slow = mode == Mode::Accurate;
    let pages = [
        (PAGE_1080, "editor-1080"),
        (PAGE_1440, "editor-1440"),
        ("a full editor page, 4K at 200 %", "editor-4k"),
        ("a page full of small text, 1080p", "dense-1080"),
        ("a terminal, 1080p", "terminal-1080"),
    ];
    for (what, name) in &pages[..if slow { 2 } else { pages.len() }] {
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
    let rows = [
        (FEW_1080, "editor-1080", 1),
        ("a few changed rows, 4K", "editor-4k", 2),
    ];
    for (what, name, scale) in &rows[..if slow { 1 } else { rows.len() }] {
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

/// One of the [`DIFFERENT`] places where rows changed, `height` pixels around
/// it, and how far down in there the changed rows start.
fn piece(page: &Picture, index: u32, height: u32) -> (Picture, u32) {
    let rows = 20 + index * 78;
    let top = rows
        .saturating_sub((height - FEW_ROWS) / 2)
        .min(page.height - height);
    (page.rows(top, height), rows - top)
}

/// Reads the same changed rows with ever more of the screen around them: a
/// reader may find nothing in a thin strip.
fn pieces(load: &mut Load, mode: Mode, page: &Picture) {
    let mut engine = Engine::new(mode);
    engine.warm();
    let rounds = if mode == Mode::Accurate { 1 } else { 5 };
    for height in PIECES {
        let (mut took, mut nothing, mut letters) = (Vec::new(), Nothing::default(), 0);
        for index in 0..DIFFERENT * rounds {
            let started = Instant::now();
            let (picture, rows) = piece(page, index % DIFFERENT, height);
            let ready = Engine::ready(&picture);
            let read = engine.read(&ready);
            let ms = started.elapsed().as_secs_f64() * 1e3;
            if nothing.add(&read, (index % DIFFERENT) as usize) {
                nothing.second_try += usize::from(trouble(&engine.read(&ready)).is_none());
                continue;
            }
            took.push(ms);
            letters += letters_in(&read, f64::from(height), f64::from(rows));
        }
        took.sort_by(f64::total_cmp);
        load.pieces.push(Piece {
            mode: mode.name().into(),
            height,
            reads: (DIFFERENT * rounds) as usize,
            nothing,
            letters,
            typical: at(&took, 0.5),
            p95: at(&took, 0.95),
        });
    }
}

/// Letters of the words that lie in the changed rows, which start at `rows`
/// in a piece `height` high.
fn letters_in(read: &Result<Parts, String>, height: f64, rows: f64) -> usize {
    let inside = rows + CUT..rows + f64::from(FEW_ROWS) - CUT;
    read.iter()
        .flatten()
        .flatten()
        .flat_map(|line| &line.words)
        .filter(|word| inside.contains(&((word.rect.y + word.rect.h / 2.0) * height)))
        .map(|word| word.text.chars().count())
        .sum()
}

/// The rows of the smallest piece that is safe in every one of these runs.
pub fn safe_height(loads: &[Load], mode: &str) -> Option<u32> {
    let safe = |height: &u32| loads.iter().all(|load| is_safe(load, mode, *height));
    PIECES
        .into_iter()
        .find(|height| !loads.is_empty() && safe(height))
}

/// In a piece this high the reader never came back with nothing, and a read
/// found at least 95 % of the letters that the best size found in this run.
/// Half a screen is the yardstick: when even that came back with nothing once,
/// no size is safe.
fn is_safe(load: &Load, mode: &str, height: u32) -> bool {
    let of = |height: u32| {
        load.pieces
            .iter()
            .find(|p| p.mode == mode && p.height == height)
            .filter(|p| p.nothing.reads() == 0 && p.letters > 0)
    };
    let a_read = |p: &Piece| p.letters as f64 / (p.reads - p.nothing.reads()).max(1) as f64;
    let best = load
        .pieces
        .iter()
        .filter(|p| p.mode == mode)
        .map(a_read)
        .fold(0.0, f64::max);
    of(PIECES[PIECES.len() - 1]).is_some() && of(height).is_some_and(|p| a_read(p) >= best * 0.95)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::say_point_match::{FracRect, OcrLine, OcrWord};

    fn words(y: f64) -> Result<Parts, String> {
        let rect = FracRect {
            x: 0.0,
            y,
            w: 0.1,
            h: 0.1,
        };
        let text = "four".to_string();
        Ok(vec![vec![OcrLine {
            words: vec![OcrWord { text, rect }],
            rect,
        }]])
    }

    #[test]
    fn a_read_of_nothing_is_counted_and_never_lost() {
        let mut nothing = Nothing::default();
        assert!(!nothing.add(&words(0.0), 0));
        assert!(nothing.add(&Ok(vec![vec![]]), 1));
        assert!(nothing.add(&Ok(vec![vec![]]), 1));
        assert!(nothing.add(&Err("it broke".into()), 2));
        assert_eq!((nothing.empty, nothing.failed, nothing.reads()), (2, 1, 3));
        assert_eq!(
            nothing.which,
            ["picture 1: no words", "picture 2: it broke"]
        );
    }

    #[test]
    fn no_times_are_no_number() {
        assert_eq!(at(&[], 0.95), 0.0);
        assert_eq!(at(&[1.0, 2.0, 3.0, 4.0], 0.5), 2.0);
        assert_eq!(at(&[1.0, 2.0, 3.0, 4.0], 0.95), 4.0);
    }

    #[test]
    fn only_letters_of_the_changed_rows_count() {
        // The piece is 132 px high and its changed rows are 33 to 99.
        assert_eq!(letters_in(&words(0.45), 132.0, 33.0), 4);
        assert_eq!(letters_in(&words(0.10), 132.0, 33.0), 0);
        assert_eq!(letters_in(&words(0.25), 132.0, 33.0), 0, "it may be cut");
        assert_eq!(letters_in(&Err(String::new()), 132.0, 33.0), 0);
    }

    /// A run whose pieces, from the smallest, had this many empty reads and
    /// letters.
    fn run(pieces: [(usize, usize); 4]) -> Load {
        let pieces = PIECES
            .into_iter()
            .zip(pieces)
            .map(|(height, (empty, letters))| Piece {
                mode: "fast".into(),
                height,
                reads: 60,
                nothing: Nothing {
                    empty,
                    ..Nothing::default()
                },
                letters,
                typical: 1.0,
                p95: 1.0,
            })
            .collect();
        Load {
            pieces,
            ..Load::default()
        }
    }

    #[test]
    fn the_smallest_safe_piece_is_found() {
        let of = [run([(1, 980), (0, 900), (0, 960), (0, 1000)])];
        assert_eq!(safe_height(&of, "fast"), Some(264));
        assert_eq!(safe_height(&of, "shrunk"), None);
        assert_eq!(safe_height(&[], "fast"), None);
    }

    #[test]
    fn a_piece_must_be_safe_in_every_run() {
        // 66 px only in the first run, 132 px only in the second.
        let first = || run([(0, 960), (0, 800), (0, 1000), (0, 1000)]);
        let second = || run([(0, 100), (0, 1000), (0, 1000), (0, 1000)]);
        assert_eq!(safe_height(&[first()], "fast"), Some(66));
        assert_eq!(safe_height(&[second()], "fast"), Some(132));
        assert_eq!(safe_height(&[first(), second()], "fast"), Some(264));
        // One empty read at 132 px moves on to the next size, not to a no.
        let once = run([(3, 900), (1, 990), (0, 1000), (0, 1000)]);
        assert_eq!(safe_height(&[once, second()], "fast"), Some(264));
        assert_eq!(safe_height(&[first(), Load::default()], "fast"), None);
    }

    #[test]
    fn a_bad_yardstick_lets_nothing_through() {
        for half_a_screen in [(60, 0), (0, 0), (1, 1000)] {
            let of = [run([(0, 1), (0, 1), (0, 1), half_a_screen])];
            assert_eq!(safe_height(&of, "fast"), None);
        }
        // Half a screen read worse than a smaller piece doesn't lower the bar.
        let of = [run([(0, 600), (0, 1000), (0, 1000), (0, 600)])];
        assert_eq!(safe_height(&of, "fast"), Some(132));
    }
}

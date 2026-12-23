//! The numbers beside the plan's stop rule, as Markdown.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use crate::load::{self, Load};
use crate::reader::Picture;
use crate::rules::{self, Cover, Rule};
use crate::score::{LEFT_LETTERS, STRICT_LETTERS, letters_left, overlaps, range};
use crate::{Read, Screen, Secret};

#[derive(Default, Clone)]
struct Count {
    of: usize,
    hidden: usize,
    strict: usize,
    partly: usize,
}

impl Count {
    fn add(&mut self, fate: Fate) {
        self.of += 1;
        self.hidden += usize::from(matches!(fate, Fate::Hidden | Fate::Strictly));
        self.strict += usize::from(fate == Fate::Strictly);
        self.partly += usize::from(fate == Fate::Partly);
    }

    fn share(&self) -> f64 {
        self.hidden as f64 / self.of.max(1) as f64
    }

    fn row(&self) -> String {
        let (low, high) = range(self.hidden, self.of);
        format!(
            "{} of {} | {:.1} % | {:.0} to {:.0} % | {} | {} | {}",
            self.hidden,
            self.of,
            self.share() * 100.0,
            low * 100.0,
            high * 100.0,
            self.strict,
            self.partly,
            self.of - self.hidden - self.partly
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Not a trace.
    Strictly,
    /// Less than [`LEFT_LETTERS`] shows.
    Hidden,
    Partly,
    Shown,
}

const HEAD: &str =
    "| Whole secret covered | Share | 95 % range | Not a trace left | Partly | Not at all |";
const LINE: &str = "| --- | --- | --- | --- | --- | --- |";

pub fn write(shots: &Path, reads: &Path, loads: &[&Path], sets: &str) -> String {
    // The held-out screens stay out of sight until the rules are frozen.
    let wanted = |set: &str| sets == "all" || sets.split(',').any(|s| s == set);
    let screens: Vec<Screen> = crate::screens(shots)
        .into_iter()
        .filter(|s| wanted(&s.set))
        .collect();
    let reads: Vec<Read> = std::fs::read_to_string(reads)
        .expect("the reads")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a read"))
        .collect();
    let mut modes: Vec<&str> = reads.iter().map(|r| r.mode.as_str()).collect();
    modes.dedup();
    let loads: Vec<Load> = loads
        .iter()
        .map(|path| {
            serde_json::from_str(&std::fs::read_to_string(path).expect("load")).expect("load")
        })
        .collect();
    let mut out = format!("# Leak guard S0: what the readers did\n\nSets: {sets}\n\n");
    for mode in modes {
        let of_mode: Vec<(&Screen, Option<&Read>)> = screens
            .iter()
            .map(|s| {
                (
                    s,
                    reads
                        .iter()
                        .find(|r| r.mode == mode && r.set == s.set && r.name == s.name),
                )
            })
            .collect();
        section(&mut out, shots, mode, &of_mode, &loads);
    }
    for (index, load) in loads.iter().enumerate() {
        machine(&mut out, load, index + 1);
    }
    out
}

fn fate(shown: f64, all: f64) -> Fate {
    if shown < STRICT_LETTERS {
        Fate::Strictly
    } else if shown < LEFT_LETTERS {
        Fate::Hidden
    } else if shown < all - LEFT_LETTERS {
        Fate::Partly
    } else {
        Fate::Shown
    }
}

/// How much more than its secrets a cover hides, in letters of the secret.
fn spill(cover: &Cover, secrets: &[Secret]) -> f64 {
    let parts: Vec<_> = secrets
        .iter()
        .flat_map(|s| &s.parts)
        .filter(|p| overlaps(&cover.rect, &p.rect))
        .collect();
    let Some(letter) = parts.iter().map(|p| p.rect.w / p.letters).reduce(f64::max) else {
        return 0.0;
    };
    // Together, not one by one: a cover over two secrets hides both.
    let inside: f64 = parts
        .iter()
        .map(|p| {
            (cover.rect.x + cover.rect.w).min(p.rect.x + p.rect.w) - cover.rect.x.max(p.rect.x)
        })
        .sum();
    (cover.rect.w - inside).max(0.0) / letter
}

/// The word for a time or a load. A slow hosted machine settles nothing, but a
/// reader that came back with nothing has not passed anywhere.
fn in_time(pass: bool, nothing: usize, reads: usize) -> String {
    if nothing > 0 || reads == 0 {
        format!("**NO PASS**: {nothing} of {reads} reads found nothing")
    } else if pass {
        "**pass**".into()
    } else {
        "unsettled here: repeat on a real machine".into()
    }
}

impl Read {
    /// Every screen has text on it, so finding none is a failure too.
    fn trouble(&self) -> Option<String> {
        let words = self.parts.iter().flatten().any(|line| !line.is_empty());
        let why = match &self.error {
            Some(why) => why.as_str(),
            None if words => return None,
            None => "no words were found",
        };
        let again = match self.second_try {
            Some(true) => "; a second try found words",
            Some(false) => "; nor did a second try",
            None => "",
        };
        Some(format!("{why}{again}"))
    }
}

/// Pages, pages with a wrong cover, wrong covers.
#[derive(Default)]
struct Pages(usize, usize, usize);

fn section(
    out: &mut String,
    shots: &Path,
    mode: &str,
    screens: &[(&Screen, Option<&Read>)],
    loads: &[Load],
) {
    let mut gate: BTreeMap<&str, Count> = BTreeMap::new();
    let mut sizes: BTreeMap<(String, String), Count> = BTreeMap::new();
    let mut cuts: BTreeMap<(&str, String, String), Count> = BTreeMap::new();
    let mut known: BTreeMap<String, Count> = BTreeMap::new();
    let (mut empty, mut holding): (BTreeMap<&str, Pages>, BTreeMap<&str, Pages>) =
        Default::default();
    let (mut seen, mut all_secrets) = (0, 0);
    let (mut failed, mut extra, mut misses, mut blind, mut spills) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (screen, read) in screens {
        let label = format!("{}/{}", screen.set, screen.name);
        let trouble = match read {
            None => Some("no read".to_string()),
            Some(read) => read.trouble(),
        };
        // What was not read is not covered: its secrets count as shown, and a
        // page without a secret does not count as clean.
        let covers: Vec<Cover> = read
            .iter()
            .flat_map(|r| &r.parts)
            .flat_map(|lines| rules::covers(lines))
            .collect();
        let drawn = (!screen.secrets.is_empty()).then(|| {
            let at = |name: &str| Picture::open(&crate::picture(shots, &screen.set, name));
            (at(&screen.name), at(&format!("{}.bare", screen.name)))
        });
        for (index, secret) in screen.secrets.iter().enumerate() {
            let (with, bare) = drawn.as_ref().expect("both pictures");
            let all: f64 = secret.parts.iter().map(|p| p.letters).sum();
            let left = |covers: &[Cover]| -> Option<f64> {
                secret
                    .parts
                    .iter()
                    .map(|p| letters_left(with, bare, &p.rect, p.letters, covers))
                    .sum()
            };
            all_secrets += 1;
            // The control: with nothing covered, the judge must find ink in
            // every part, and all of it showing.
            let control = left(&[]);
            seen += usize::from(control.is_some_and(|shown| shown > all - 0.01));
            let Some(shown) = left(&covers) else {
                blind.push(format!("- {label}, secret {}", index + 1));
                continue;
            };
            let fate = fate(shown, all);
            if !screen.listed {
                known.entry(screen.situation.clone()).or_default().add(fate);
                continue;
            }
            let px = screen.px * screen.scale;
            sizes
                .entry((screen.set.clone(), format!("{px:04.1}")))
                .or_default()
                .add(fate);
            if px >= 12.0 {
                gate.entry(&screen.set).or_default().add(fate);
                for (cut, value) in [
                    ("kind", &secret.kind),
                    ("theme", &screen.theme),
                    ("situation", &screen.situation),
                ] {
                    cuts.entry((cut, screen.set.clone(), value.clone()))
                        .or_default()
                        .add(fate);
                }
            }
            if matches!(fate, Fate::Partly | Fate::Shown) {
                misses.push(format!(
                    "- {label} ({px:.1} px), {}: {shown:.1} of {all:.0} letters show",
                    secret.kind
                ));
            }
        }
        let (right, wrong): (Vec<&Cover>, Vec<&Cover>) = covers.iter().partition(|c| {
            screen
                .secrets
                .iter()
                .flat_map(|s| &s.parts)
                .any(|p| overlaps(&c.rect, &p.rect))
        });
        spills.extend(right.iter().map(|c| spill(c, &screen.secrets)));
        if let Some(why) = trouble {
            failed.push(format!("- {label}: {why}"));
        } else {
            let pages = if screen.secrets.is_empty() {
                &mut empty
            } else {
                &mut holding
            };
            let Pages(pages, bad, count) = pages.entry(&screen.set).or_default();
            *pages += 1;
            *bad += usize::from(!wrong.is_empty());
            *count += wrong.len();
        }
        for cover in wrong {
            let rule = match cover.rule {
                Rule::Shape => "shape",
                Rule::Name => "name",
                Rule::Random => "random",
            };
            extra.push(format!(
                "- {label}: `{}` ({rule})",
                cover.text.chars().take(48).collect::<String>()
            ));
        }
    }

    let _ = writeln!(out, "## Reader: {mode}\n");
    let ok = if seen == all_secrets {
        ""
    } else {
        " **THE JUDGE IS BLIND TO SOME: no number below counts.**"
    };
    let _ = writeln!(
        out,
        "**Control:** with no covers the judge saw {seen} of {all_secrets} secrets in full.{ok}\n"
    );
    if !blind.is_empty() {
        let _ = writeln!(out, "{}\n", blind.join("\n"));
    }
    if !failed.is_empty() {
        let _ = writeln!(
            out,
            "**Not read, although there is text: {} screens.** Their secrets count as shown, and they are no clean pages.\n\n{}\n",
            failed.len(),
            failed.join("\n")
        );
    }
    let _ = writeln!(
        out,
        "### Against the stop rule\n\n| | Measured | Pass | Stop | |\n| --- | --- | --- | --- | --- |"
    );
    let word = |pass: bool, stop: bool| {
        if pass {
            "**pass**"
        } else if stop {
            "**STOP**"
        } else {
            "**in between**"
        }
    };
    for (set, count) in &gate {
        let word = if *set == "held-out" {
            word(count.share() >= 0.95, count.share() < 0.9)
        } else {
            "not judged: the rules' author wrote it"
        };
        let _ = writeln!(
            out,
            "| Whole secret covered, letters of 12 screen pixels and up, {set} | {:.1} % ({} of {}; not a trace of {}) | 95 % | under 90 % | {word} |",
            count.share() * 100.0,
            count.hidden,
            count.of,
            count.strict
        );
    }
    for (what, pages) in [
        ("without a secret", &empty),
        ("that hold a secret, beside it", &holding),
    ] {
        for (set, Pages(pages, bad, count)) in pages {
            let share = *bad as f64 / *pages as f64;
            let _ = writeln!(
                out,
                "| Pages {what} that got a wrong cover, {set} | {bad} of {pages} ({count} covers) | 1 in 20 | more than 1 in 5 | {} |",
                word(share <= 0.05, share > 0.2)
            );
        }
    }
    // The worse of the runs counts.
    let time = |out: &mut String, label: &str, what: &str, pass: f64, stop: Option<f64>| {
        let found: Vec<_> = loads
            .iter()
            .flat_map(|l| &l.rows)
            .filter(|t| t.mode == mode && t.what == what)
            .collect();
        if let Some(p95) = found.iter().map(|t| t.p95).reduce(f64::max) {
            let nothing = found.iter().map(|t| t.nothing.reads()).sum();
            let word = in_time(p95 <= pass, nothing, found.iter().map(|t| t.reads).sum());
            let stop = stop.map_or("-".into(), |s| format!("{s:.0} ms"));
            let _ = writeln!(
                out,
                "| {label}, 95 % within | {p95:.0} ms | {pass:.0} ms | {stop} | {word} |"
            );
        }
    };
    // The rule that decides, set before any built-in reader was timed: the
    // smallest piece around the changed rows that every run read safely.
    let safe: Vec<_> = loads
        .iter()
        .filter_map(|l| load::smallest_piece(l, mode))
        .collect();
    if loads
        .iter()
        .any(|l| l.pieces.iter().any(|p| p.mode == mode))
    {
        let height = safe.iter().map(|p| p.height).max().unwrap_or(0);
        let pieces = || {
            loads
                .iter()
                .flat_map(|l| &l.pieces)
                .filter(|p| p.mode == mode && p.height == height)
        };
        let nothing = pieces().map(|p| p.nothing.reads()).sum();
        let p95 = pieces().map(|p| p.p95).fold(0.0, f64::max);
        let (piece, word) = if safe.len() < loads.len() {
            ("no piece is safe".to_string(), "**NO PASS**".to_string())
        } else {
            (
                format!("{p95:.0} ms, read as {height} px"),
                in_time(p95 <= 40.0, nothing, pieces().map(|p| p.reads).sum()),
            )
        };
        let _ = writeln!(
            out,
            "| A few changed rows, 1080p, in the smallest safe piece, 95 % within | {piece} | 40 ms | 100 ms | {word} |"
        );
    }
    time(
        out,
        "A full editor page, 1080p",
        load::PAGE_1080,
        120.0,
        Some(250.0),
    );
    time(
        out,
        "A full editor page, 1440p",
        load::PAGE_1440,
        150.0,
        None,
    );
    let runs = |what: &str| {
        let of: Vec<_> = loads
            .iter()
            .flat_map(|l| &l.runs)
            .filter(|r| r.mode == mode && r.what == what)
            .collect();
        let cores = of.iter().map(|r| r.cores).reduce(f64::max)?;
        let nothing: usize = of.iter().map(|r| r.nothing.reads()).sum();
        Some((cores, nothing, of.iter().map(|r| r.reads).sum()))
    };
    for (label, what, pass, stop) in [
        (
            "Scrolling without a stop, cores busy",
            load::SCROLLING,
            1.0,
            "2",
        ),
        (
            "Typing, cores busy (a budget, not in the stop rule)",
            load::TYPING,
            0.1,
            "-",
        ),
    ] {
        if let Some((cores, nothing, reads)) = runs(what) {
            let word = in_time(cores <= pass, nothing, reads);
            let _ = writeln!(out, "| {label} | {cores:.2} | {pass} | {stop} | {word} |");
        }
    }
    spills.sort_by(f64::total_cmp);
    if let (Some(typical), Some(worst)) = (spills.get(spills.len() / 2), spills.last()) {
        let wide = spills.iter().filter(|s| **s > 4.0).count();
        let _ = writeln!(
            out,
            "\n**How much a right cover hides besides the secret:** typically {typical:.1} letters, at most {worst:.0}; more than 4 letters in {wide} of {} covers.",
            spills.len()
        );
    }
    let _ = writeln!(
        out,
        "\n### By the letters' height in screen pixels\n\n| Set | Height {HEAD}\n| --- | --- {LINE}"
    );
    for ((set, px), count) in &sizes {
        let _ = writeln!(
            out,
            "| {set} | {} | {} |",
            px.trim_start_matches('0'),
            count.row()
        );
    }
    for cut in ["kind", "theme", "situation"] {
        let _ = writeln!(
            out,
            "\n### By {cut}, 12 screen pixels and up\n\n| Set | {cut} {HEAD}\n| --- | --- {LINE}"
        );
        for ((_, set, value), count) in cuts.iter().filter(|((c, _, _), _)| *c == cut) {
            let _ = writeln!(out, "| {set} | {value} | {} |", count.row());
        }
    }
    let _ = writeln!(
        out,
        "\n### Known misses, never counted above\n\n| Situation {HEAD}\n| --- {LINE}"
    );
    for (situation, count) in &known {
        let _ = writeln!(out, "| {situation} | {} |", count.row());
    }
    let _ = writeln!(
        out,
        "\n<details><summary>Every miss ({}) and every wrong cover ({})</summary>\n\n{}\n\n{}\n\n</details>\n",
        misses.len(),
        extra.len(),
        misses.join("\n"),
        extra.join("\n")
    );
}

fn nothing(of: &load::Nothing) -> String {
    match of.reads() {
        0 => "0".into(),
        reads => format!(
            "**{reads}** ({} on a second try; {})",
            of.second_try,
            of.which.join(", ")
        ),
    }
}

fn machine(out: &mut String, load: &Load, run: usize) {
    let _ = writeln!(out, "## Time and load, run {run}\n");
    let _ = writeln!(
        out,
        "Processor time and memory are this program's own. Work the system does for the reader in another process, such as Apple's Neural Engine service, is not in them.\n"
    );
    if !load.note.is_empty() {
        let _ = writeln!(out, "{}\n", load.note);
    }
    for (mode, ms) in &load.warm {
        let _ = writeln!(out, "- {mode}: ready in {ms:.0} ms");
    }
    let _ = writeln!(
        out,
        "\nEvery picture is full of text. The times are those of the reads that found words.\n\n| Reader | What | Reads | Found nothing | First | Typical | 95 % within | Worst | Processor time a read |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    );
    for t in &load.rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms |",
            t.mode,
            t.what,
            t.reads,
            nothing(&t.nothing),
            t.first,
            t.typical,
            t.p95,
            t.worst,
            t.cpu
        );
    }
    let _ = writeln!(
        out,
        "\nThe same changed rows, read with more of the screen around them. Letters are those found in the changed rows.\n\n| Reader | Rows read | Reads | Found nothing | Letters | Typical | 95 % within |\n| --- | --- | --- | --- | --- | --- | --- |"
    );
    for p in &load.pieces {
        let _ = writeln!(
            out,
            "| {} | {} px | {} | {} | {} | {:.0} ms | {:.0} ms |",
            p.mode,
            p.height,
            p.reads,
            nothing(&p.nothing),
            p.letters,
            p.typical,
            p.p95
        );
    }
    let _ = writeln!(
        out,
        "\n| Reader | 10 seconds of | Found nothing | Cores busy | Reads a second | Memory before | Reader ready | Most | After letting go |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    );
    for r in &load.runs {
        let _ = writeln!(
            out,
            "| {} | {} | {} of {} | {:.2} | {:.1} | {:.0} MB | {:.0} MB | {:.0} MB | {:.0} MB |",
            r.mode,
            r.what,
            r.nothing.reads(),
            r.reads,
            r.cores,
            r.reads_a_second,
            r.before,
            r.warm,
            r.most,
            r.after
        );
    }
    let _ = writeln!(out, "\nFinding what changed, whole picture, one core:\n");
    for (what, ms) in &load.compare {
        let _ = writeln!(out, "- {what}: {ms:.1} ms");
    }
    let _ = writeln!(out);
}

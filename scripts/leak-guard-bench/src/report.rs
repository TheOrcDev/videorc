//! The numbers beside the plan's stop rule, as Markdown.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use crate::load::Load;
use crate::reader::Picture;
use crate::rules::{self, Rule};
use crate::score::{LEFT_LETTERS, letters_left, overlaps, range};
use crate::{Read, Screen};

#[derive(Default, Clone)]
struct Count {
    of: usize,
    hidden: usize,
    partly: usize,
}

impl Count {
    fn add(&mut self, part: Fate) {
        self.of += 1;
        self.hidden += usize::from(part == Fate::Hidden);
        self.partly += usize::from(part == Fate::Partly);
    }

    fn share(&self) -> f64 {
        self.hidden as f64 / self.of.max(1) as f64
    }

    fn row(&self) -> String {
        let (low, high) = range(self.hidden, self.of);
        format!(
            "{} of {} | {:.1} % | {:.0} to {:.0} % | {} | {}",
            self.hidden,
            self.of,
            self.share() * 100.0,
            low * 100.0,
            high * 100.0,
            self.partly,
            self.of - self.hidden - self.partly
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Hidden,
    Partly,
    Shown,
}

const HEAD: &str = "| Whole secret covered | Share | 95 % range | Partly | Not at all |\n";

pub fn write(shots: &Path, reads: &Path, load: Option<&Path>, sets: &str) -> String {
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
    let load: Option<Load> = load.map(|path| {
        serde_json::from_str(&std::fs::read_to_string(path).expect("load")).expect("load")
    });
    let mut out = format!("# Leak guard S0: what the readers did\n\nSets: {sets}\n\n");
    for mode in modes {
        let of_mode: Vec<(&Screen, &Read)> = screens
            .iter()
            .filter_map(|s| {
                Some((
                    s,
                    reads
                        .iter()
                        .find(|r| r.mode == mode && r.set == s.set && r.name == s.name)?,
                ))
            })
            .collect();
        section(&mut out, shots, mode, &of_mode, load.as_ref());
    }
    if let Some(load) = &load {
        machine(&mut out, load);
    }
    out
}

fn section(
    out: &mut String,
    shots: &Path,
    mode: &str,
    screens: &[(&Screen, &Read)],
    load: Option<&Load>,
) {
    let mut gate: BTreeMap<&str, Count> = BTreeMap::new();
    let mut cuts: BTreeMap<(String, String, String), Count> = BTreeMap::new();
    let mut known: BTreeMap<String, Count> = BTreeMap::new();
    let mut control = (0, 0);
    let mut empty: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    let (mut extra, mut failed) = (Vec::new(), Vec::new());
    let mut misses = Vec::new();
    for (screen, read) in screens {
        if let Some(why) = &read.error {
            failed.push(format!("{}/{}: {why}", screen.set, screen.name));
        }
        let covers = rules::covers(&read.lines);
        let picture = (!screen.secrets.is_empty())
            .then(|| Picture::open(&crate::picture(shots, &screen.set, &screen.name)));
        for secret in &screen.secrets {
            let picture = picture.as_ref().expect("a picture");
            let left = |covers: &[rules::Cover]| -> (f64, f64) {
                let parts = secret
                    .parts
                    .iter()
                    .map(|p| letters_left(picture, &p.rect, p.letters, covers));
                (parts.sum(), secret.parts.iter().map(|p| p.letters).sum())
            };
            let (shown, all) = left(&covers);
            let fate = if shown < LEFT_LETTERS {
                Fate::Hidden
            } else if shown < all - LEFT_LETTERS {
                Fate::Partly
            } else {
                Fate::Shown
            };
            // The control run: with nothing covered, the judge must see it all.
            control.1 += 1;
            control.0 += usize::from(left(&[]).0 > all - LEFT_LETTERS);
            if !screen.listed {
                known.entry(screen.situation.clone()).or_default().add(fate);
                continue;
            }
            let small = screen.px * screen.scale < 12.0;
            if !small {
                gate.entry(&screen.set).or_default().add(fate);
            }
            for (cut, value) in [
                ("kind", secret.kind.clone()),
                (
                    "letters on screen",
                    format!("{:02.0} px", screen.px * screen.scale),
                ),
                ("theme", screen.theme.clone()),
                ("situation", screen.situation.clone()),
            ] {
                cuts.entry((screen.set.clone(), cut.to_string(), value))
                    .or_default()
                    .add(fate);
            }
            if fate != Fate::Hidden {
                misses.push(format!(
                    "- {}/{}, {}: {shown:.1} of {all:.0} letters show",
                    screen.set, screen.name, secret.kind
                ));
            }
        }
        let wrong: Vec<_> = covers
            .iter()
            .filter(|c| {
                !screen
                    .secrets
                    .iter()
                    .flat_map(|s| &s.parts)
                    .any(|p| overlaps(&c.rect, &p.rect))
            })
            .collect();
        if screen.secrets.is_empty() {
            let (pages, bad, count) = empty.entry(&screen.set).or_default();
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
                "- {}/{}: `{}` ({rule})",
                screen.set,
                screen.name,
                cover.text.chars().take(48).collect::<String>()
            ));
        }
    }

    let _ = writeln!(out, "## Reader: {mode}\n");
    let _ = writeln!(
        out,
        "**Control:** with no covers the judge saw {} of {} secrets in full.\n",
        control.0, control.1
    );
    if !failed.is_empty() {
        let _ = writeln!(
            out,
            "**Failed reads:** {}\n\n{}\n",
            failed.len(),
            failed.join("\n")
        );
    }
    let _ = writeln!(
        out,
        "### Against the stop rule\n\n| | Measured | Pass | Stop | |\n| --- | --- | --- | --- | --- |"
    );
    for (set, count) in &gate {
        let word = if *set == "held-out" {
            if count.share() >= 0.95 {
                "**pass**"
            } else if count.share() < 0.9 {
                "**STOP**"
            } else {
                "**in between**"
            }
        } else {
            "not judged: the rules' author wrote it"
        };
        let _ = writeln!(
            out,
            "| Whole secret covered, 12 px and up, {set} | {:.1} % ({} of {}) | 95 % | under 90 % | {word} |",
            count.share() * 100.0,
            count.hidden,
            count.of
        );
    }
    for (set, (pages, bad, count)) in &empty {
        let share = *bad as f64 / (*pages).max(1) as f64;
        let word = if share <= 0.05 {
            "**pass**"
        } else if share > 0.2 {
            "**STOP**"
        } else {
            "**in between**"
        };
        let _ = writeln!(
            out,
            "| Pages without a secret that got a cover, {set} | {bad} of {pages} ({count} covers) | 1 in 20 | more than 1 in 5 | {word} |"
        );
    }
    if let Some(load) = load {
        let mut time = |label: &str, what: &str, pass: f64, stop: Option<f64>| {
            if let Some(t) = load.rows.iter().find(|t| t.mode == mode && t.what == what) {
                let word = if t.p95 <= pass {
                    "**pass**"
                } else {
                    "unsettled here: repeat on a real machine"
                };
                let stop = stop.map_or("-".into(), |s| format!("{s:.0} ms"));
                let _ = writeln!(
                    out,
                    "| {label}, 95 % within | {:.0} ms | {pass:.0} ms | {stop} | {word} |",
                    t.p95
                );
            }
        };
        time(
            "A few changed rows, 1080p",
            "a few changed rows, 1080p",
            40.0,
            Some(100.0),
        );
        time(
            "A full editor page, 1080p",
            "a full editor page, 1080p",
            120.0,
            Some(250.0),
        );
        time(
            "A full editor page, 1440p",
            "a full editor page, 1440p",
            150.0,
            None,
        );
        for run in load
            .runs
            .iter()
            .filter(|r| r.mode == mode && r.what.starts_with("scrolling"))
        {
            let word = if run.cores <= 1.0 {
                "**pass**"
            } else {
                "unsettled here: repeat on a real machine"
            };
            let _ = writeln!(
                out,
                "| Scrolling without a stop, cores busy | {:.2} | 1 | 2 | {word} |",
                run.cores
            );
        }
    }
    for cut in ["kind", "letters on screen", "theme", "situation"] {
        let _ = writeln!(
            out,
            "\n### By {cut}\n\n| Set | {cut} {HEAD}| --- | --- | --- | --- | --- | --- | --- |"
        );
        for ((set, _, value), count) in cuts.iter().filter(|((_, c, _), _)| c == cut) {
            let _ = writeln!(out, "| {set} | {value} | {} |", count.row());
        }
    }
    let _ = writeln!(
        out,
        "\n### Known misses, never counted above\n\n| Situation {HEAD}| --- | --- | --- | --- | --- | --- |"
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

fn machine(out: &mut String, load: &Load) {
    let _ = writeln!(
        out,
        "## The machine: {}, {} cores\n",
        load.system, load.cores
    );
    let _ = writeln!(
        out,
        "| Reader | What | Reads | First | Typical | 95 % within | Worst | Processor time a read |\n| --- | --- | --- | --- | --- | --- | --- | --- |"
    );
    for t in &load.rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms |",
            t.mode, t.what, t.reads, t.first, t.typical, t.p95, t.worst, t.cpu
        );
    }
    let _ = writeln!(
        out,
        "\n| Reader | 10 seconds of | Cores busy | Reads a second | Memory before | Reader loaded | Most | After letting go |\n| --- | --- | --- | --- | --- | --- | --- | --- |"
    );
    for r in &load.runs {
        let _ = writeln!(
            out,
            "| {} | {} | {:.2} | {:.1} | {:.0} MB | {:.0} MB | {:.0} MB | {:.0} MB |",
            r.mode, r.what, r.cores, r.reads_a_second, r.before, r.warm, r.most, r.after
        );
    }
    let _ = writeln!(out, "\nFinding what changed, whole picture, one core:\n");
    for (what, ms) in &load.compare {
        let _ = writeln!(out, "- {what}: {ms:.1} ms");
    }
}

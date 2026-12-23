//! Plan 282 S0: can the readers built into macOS and Windows find keys on a
//! screen, fast enough and well enough? See README.md.
//!
//!   leak-guard-bench read  <shots> <reads.jsonl>   every picture, once, in every mode
//!   leak-guard-bench load  <shots> <load.json>     time, processor and memory
//!   leak-guard-bench score <shots> <reads.jsonl> <load.json,…|-> <set,set|all> > report.md

mod load;
mod reader;
mod report;
mod rules;
mod say_point_match {
    #![allow(dead_code)]
    include!(concat!(env!("OUT_DIR"), "/boxes.rs"));
}
mod score;
mod screen_frames {
    // The backend's own text, checked by its own gates.
    #![allow(dead_code, clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/picture.rs"));

    /// The readers name this type in a function the tool never calls.
    pub(crate) struct ScreenFrameView;
    impl ScreenFrameView {
        pub(crate) fn bgra(&self, _: u32) -> Result<BgraImage, ()> {
            Err(())
        }
        #[cfg(target_os = "macos")]
        pub(crate) fn pixel_buffer(&self) -> Option<&objc2_core_video::CVPixelBuffer> {
            None
        }
    }
}
mod usage;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use reader::{Engine, Mode, Picture};
use rules::{Rect, Word};
use serde::{Deserialize, Serialize};

/// One screen, as `screens/render.mjs` wrote it down.
#[derive(Debug, Deserialize)]
pub struct Screen {
    pub set: String,
    pub name: String,
    pub situation: String,
    /// It holds what the plan says Leak guard covers.
    pub listed: bool,
    pub theme: String,
    pub px: f64,
    pub scale: f64,
    pub width: u32,
    pub height: u32,
    pub secrets: Vec<Secret>,
}

#[derive(Debug, Deserialize)]
pub struct Secret {
    pub kind: String,
    pub parts: Vec<Part>,
}

/// One line's part of a secret.
#[derive(Debug, Deserialize)]
pub struct Part {
    pub rect: Rect,
    pub letters: f64,
}

/// One picture read in one mode.
#[derive(Debug, Serialize, Deserialize)]
pub struct Read {
    pub set: String,
    pub name: String,
    pub mode: String,
    pub ms: f64,
    pub error: Option<String>,
    /// After a read that failed or found no words: did the same picture, read
    /// once more, give words? Only told; the first read is what counts.
    #[serde(default)]
    pub second_try: Option<bool>,
    /// Lines of words, for each part the picture was read in.
    pub parts: Vec<Vec<Vec<Word>>>,
}

pub fn screens(shots: &Path) -> Vec<Screen> {
    let text = std::fs::read_to_string(shots.join("screens.json")).expect("screens.json");
    serde_json::from_str(&text).expect("screens")
}

pub fn picture(shots: &Path, set: &str, name: &str) -> PathBuf {
    shots.join(set).join(format!("{name}.png"))
}

fn read(shots: &Path, out: &Path) {
    let mut out = std::io::BufWriter::new(std::fs::File::create(out).expect("the reads file"));
    let screens = screens(shots);
    for mode in Mode::HERE {
        let mut engine = Engine::new(*mode);
        let started = Instant::now();
        engine.warm();
        eprintln!(
            "{}: warmed in {:.0} ms",
            mode.name(),
            started.elapsed().as_secs_f64() * 1e3
        );
        for screen in &screens {
            let picture = Picture::open(&picture(shots, &screen.set, &screen.name));
            let (w, h) = (f64::from(picture.width), f64::from(picture.height));
            let ready = Engine::ready(&picture);
            let started = Instant::now();
            let read = engine.read(&ready);
            let ms = started.elapsed().as_secs_f64() * 1e3;
            let words =
                |read: &Result<reader::Parts, String>| read.as_ref().is_ok_and(reader::found_words);
            let second_try = (!words(&read)).then(|| words(&engine.read(&ready)));
            let (parts, error) = match read {
                Ok(parts) => (parts, None),
                Err(why) => (Vec::new(), Some(why)),
            };
            let word = |word: say_point_match::OcrWord| Word {
                text: word.text,
                rect: Rect {
                    x: word.rect.x * w,
                    y: word.rect.y * h,
                    w: word.rect.w * w,
                    h: word.rect.h * h,
                },
            };
            let line = |line: say_point_match::OcrLine| {
                line.words.into_iter().map(word).collect::<Vec<_>>()
            };
            let parts = parts
                .into_iter()
                .map(|lines| lines.into_iter().map(line).collect())
                .collect();
            let read = Read {
                set: screen.set.clone(),
                name: screen.name.clone(),
                mode: mode.name().into(),
                ms,
                error,
                second_try,
                parts,
            };
            serde_json::to_writer(&mut out, &read).expect("a read");
            out.write_all(b"\n").expect("a line");
        }
        eprintln!(
            "{}: {} pictures in {:.1} s",
            mode.name(),
            screens.len(),
            started.elapsed().as_secs_f64()
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["read", shots, out] => read(shots.as_ref(), out.as_ref()),
        ["load", shots, out] => load::all(shots.as_ref(), out.as_ref()),
        ["load", shots, out, mode, what] => load::one(shots.as_ref(), out.as_ref(), mode, what),
        ["score", shots, reads, load, sets] => {
            let loads: Vec<&Path> = load
                .split(',')
                .filter(|l| *l != "-")
                .map(Path::new)
                .collect();
            print!(
                "{}",
                report::write(shots.as_ref(), reads.as_ref(), &loads, sets)
            );
        }
        _ => {
            eprintln!(
                "read <shots> <reads.jsonl> | load <shots> <load.json> | score <shots> <reads.jsonl> <load.json,…|-> <set,set|all>"
            );
            std::process::exit(2);
        }
    }
}

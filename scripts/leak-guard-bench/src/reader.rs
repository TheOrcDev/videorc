//! The app's own screen readers (`build.rs` takes them from the backend),
//! behind one small interface.

use crate::say_point_match::OcrLine;

/// What was read, for each part the picture was read in: one, but for a large
/// picture in [`Mode::Parts`]. The rules look at each part by itself, because
/// two parts show the same words.
pub type Parts = Vec<Vec<OcrLine>>;

pub fn found_words(parts: &Parts) -> bool {
    parts.iter().flatten().any(|line| !line.words.is_empty())
}

/// What a mode reads with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// macOS, the level Point ships.
    Fast,
    /// macOS, the slower level.
    Accurate,
    /// Windows as Point ships it: at most 2560 px wide.
    Shrunk,
    /// Windows with every pixel: a picture larger than one read may be is read
    /// in overlapping parts, one after another.
    Parts,
}

impl Mode {
    pub const HERE: &'static [Mode] = if cfg!(target_os = "macos") {
        &[Mode::Fast, Mode::Accurate]
    } else if cfg!(windows) {
        &[Mode::Shrunk, Mode::Parts]
    } else {
        &[]
    };

    pub fn name(self) -> &'static str {
        match self {
            Mode::Fast => "fast",
            Mode::Accurate => "accurate",
            Mode::Shrunk => "shrunk",
            Mode::Parts => "parts",
        }
    }
}

/// Tight BGRA rows.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Picture {
    pub fn open(path: &std::path::Path) -> Picture {
        let image = image::open(path)
            .unwrap_or_else(|why| panic!("{}: {why}", path.display()))
            .to_rgba8();
        let (width, height) = image.dimensions();
        let mut bgra = image.into_raw();
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px.swap(0, 2));
        Picture {
            width,
            height,
            bgra,
        }
    }

    /// The same page moved up by `by` rows, what leaves at the top coming back
    /// at the bottom: another picture for the reader, as much work.
    pub fn rolled(&self, by: u32) -> Picture {
        let mut bgra = self.bgra.clone();
        bgra.rotate_left((by % self.height) as usize * self.width as usize * 4);
        Picture { bgra, ..*self }
    }

    #[cfg(windows)]
    fn columns(&self, x: u32, width: u32) -> Picture {
        let (row, from) = (self.width as usize * 4, x as usize * 4);
        let bgra = self
            .bgra
            .chunks_exact(row)
            .flat_map(|r| &r[from..from + width as usize * 4])
            .copied()
            .collect();
        Picture {
            width,
            height: self.height,
            bgra,
        }
    }

    /// `rows` rows from `y`, full width: what a small change makes us read.
    pub fn rows(&self, y: u32, rows: u32) -> Picture {
        let row = self.width as usize * 4;
        let y = y.min(self.height.saturating_sub(rows)) as usize;
        Picture {
            width: self.width,
            height: rows,
            bgra: self.bgra[y * row..(y + rows as usize) * row].to_vec(),
        }
    }
}

/// The readers name this type in a function the tool never calls.
#[cfg(any(target_os = "macos", windows))]
struct Ask;

#[cfg(target_os = "macos")]
mod here {
    #![allow(dead_code, clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/macos.rs"));

    pub struct Ready(CFRetained<CVPixelBuffer>);
    pub struct Engine(Reader);

    impl Engine {
        pub fn new(mode: super::Mode) -> Self {
            Self(if mode == super::Mode::Accurate {
                Reader::accurate()
            } else {
                Reader::new()
            })
        }
        pub fn warm(&mut self) {
            self.0.warm(None);
        }
        /// The capture hands the app a pixel buffer, so making one is not
        /// part of a read.
        pub fn ready(picture: &super::Picture) -> Ready {
            Ready(
                pixel_buffer_from_bgra(picture.width, picture.height, &picture.bgra)
                    .expect("a pixel buffer"),
            )
        }
        pub fn read(&mut self, ready: &Ready) -> Result<super::Parts, String> {
            self.0.read_buffer(&ready.0).map(|lines| vec![lines])
        }
    }
}

#[cfg(windows)]
include!(concat!(env!("OUT_DIR"), "/warm_up.rs"));

#[cfg(windows)]
mod here {
    #![allow(dead_code, clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/windows.rs"));

    pub struct Ready(super::Picture);
    pub struct Engine(Reader, super::Mode);

    impl Engine {
        pub fn new(mode: super::Mode) -> Self {
            Self(Reader::new(), mode)
        }
        pub fn warm(&mut self) {
            self.0.warm(None);
        }
        pub fn ready(picture: &super::Picture) -> Ready {
            Ready(picture.clone())
        }
        /// Shrinking, cutting and the copy into Windows' bitmap are part of a
        /// read.
        pub fn read(&mut self, ready: &Ready) -> Result<super::Parts, String> {
            let picture = &ready.0;
            let most = OcrEngine::MaxImageDimension()
                .unwrap_or(MAX_READ_SIDE)
                .clamp(64, MAX_READ_SIDE);
            if picture.width.max(picture.height) <= most {
                return self
                    .0
                    .read_bgra(picture.width, picture.height, &picture.bgra)
                    .map(|lines| vec![lines]);
            }
            if self.1 == super::Mode::Parts && picture.height <= most {
                // Two parts of 2560 px share 1280 px of a 4K screen, so any
                // line shorter than that is whole in one of them.
                let parts = (picture.width - most).div_ceil(most / 2) + 1;
                let mut read = Vec::new();
                for part in 0..parts {
                    let x = (picture.width - most) * part / (parts - 1);
                    let cut = picture.columns(x, most);
                    let mut lines = self.0.read_bgra(cut.width, cut.height, &cut.bgra)?;
                    for line in &mut lines {
                        let (left, share) = (
                            f64::from(x) / f64::from(picture.width),
                            f64::from(most) / f64::from(picture.width),
                        );
                        for rect in line
                            .words
                            .iter_mut()
                            .map(|w| &mut w.rect)
                            .chain([&mut line.rect])
                        {
                            (rect.x, rect.w) = (left + rect.x * share, rect.w * share);
                        }
                    }
                    read.push(lines);
                }
                return Ok(read);
            }
            let small = crate::screen_frames::downscale_bgra(
                &picture.bgra,
                picture.width,
                picture.height,
                picture.width as usize * 4,
                most,
            )
            .ok_or("The picture could not be shrunk.")?;
            self.0
                .read_bgra(small.width, small.height, &small.bytes)
                .map(|lines| vec![lines])
        }
    }

    /// What a report should say about this reader.
    pub fn note() -> String {
        let most = OcrEngine::MaxImageDimension().unwrap_or(0);
        format!(
            "Windows reads at most {most} pixels a side at once; the app shrinks to {MAX_READ_SIDE}."
        )
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod here {
    /// No built-in reader here: `score` still runs, on reads made elsewhere.
    pub struct Ready;
    pub struct Engine;

    impl Engine {
        pub fn new(_: super::Mode) -> Self {
            Self
        }
        pub fn warm(&mut self) {}
        pub fn ready(_: &super::Picture) -> Ready {
            Ready
        }
        pub fn read(&mut self, _: &Ready) -> Result<super::Parts, String> {
            Err("No built-in reader on this system.".to_string())
        }
    }
}

pub use here::Engine;
#[cfg(windows)]
pub use here::note;

#[cfg(not(windows))]
pub fn note() -> String {
    String::new()
}

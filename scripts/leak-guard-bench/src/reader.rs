//! The app's own screen readers (`build.rs` takes them from the backend),
//! behind one small interface.

use crate::say_point_match::OcrLine;

/// What a mode reads with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// macOS, the level Point ships.
    Fast,
    /// macOS, the slower level.
    Accurate,
    /// Windows as Point ships it: at most 2560 px wide.
    Shrunk,
    /// Windows with every pixel.
    Full,
}

impl Mode {
    pub const HERE: &'static [Mode] = if cfg!(target_os = "macos") {
        &[Mode::Fast, Mode::Accurate]
    } else if cfg!(windows) {
        &[Mode::Shrunk, Mode::Full]
    } else {
        &[]
    };

    pub fn name(self) -> &'static str {
        match self {
            Mode::Fast => "fast",
            Mode::Accurate => "accurate",
            Mode::Shrunk => "shrunk",
            Mode::Full => "full",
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
        pub fn read(&mut self, ready: &Ready) -> Result<Vec<super::OcrLine>, String> {
            self.0.read_buffer(&ready.0)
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
        /// Shrinking and the copy into Windows' bitmap are part of a read.
        pub fn read(&mut self, ready: &Ready) -> Result<Vec<super::OcrLine>, String> {
            let picture = &ready.0;
            let most = OcrEngine::MaxImageDimension().unwrap_or(MAX_READ_SIDE);
            let most = if self.1 == super::Mode::Shrunk {
                most.clamp(64, MAX_READ_SIDE)
            } else {
                most
            };
            if picture.width.max(picture.height) <= most {
                return self
                    .0
                    .read_bgra(picture.width, picture.height, &picture.bgra);
            }
            let small = crate::screen_frames::downscale_bgra(
                &picture.bgra,
                picture.width,
                picture.height,
                picture.width as usize * 4,
                most,
            )
            .ok_or("The picture could not be shrunk.")?;
            self.0.read_bgra(small.width, small.height, &small.bytes)
        }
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
        pub fn read(&mut self, _: &Ready) -> Result<Vec<super::OcrLine>, String> {
            Err("No built-in reader on this system.".to_string())
        }
    }
}

pub use here::Engine;

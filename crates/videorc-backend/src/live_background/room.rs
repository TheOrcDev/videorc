//! Room backgrounds: a sharp still picture of a room with a few small films
//! laid over it, and lights that swell and fade.
//!
//! - **The files** lie beside the look's poster in the bundled folder:
//!   `room-<name>.json` (this module's [`Room`]), the films (H.264, 30
//!   pictures a second, each with its own length) and the light pictures.
//!   `scripts/pack-room.mjs` writes them. The poster is the still, and it
//!   holds every film's first picture, so it is complete by itself.
//! - **One decoder.** One FFmpeg reads every film and lays them side by side
//!   in one picture, the strip, in the films' own colours (YUV 4:2:0). So
//!   films of one length always stay in step, and a renderer uploads one
//!   picture.
//! - **The renderer asks, nothing pushes.** [`RoomFilms::picture_at`] gives
//!   the strip that is due at a tick's instant. The reading thread keeps
//!   [`READ_AHEAD`] pictures ready and then waits, and the full pipe holds
//!   FFmpeg back: while nobody draws the room, nothing runs.
//! - **It never fails loudly.** Without a decoder the still stays, which is
//!   the whole room, only without movement. Without the list or a picture the
//!   poster shows, as for every live background that can't be drawn.
//! - **Files are read on the reading thread**, never on a render thread.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::looks::{LiveLook, Uniforms, uniforms};
use crate::process_job::spawn_owned_std;
use crate::protocol::LiveBackgroundId;

/// The room a background is, by the name its files carry; `None` for every
/// background drawn by a shader alone.
pub fn room_name(id: LiveBackgroundId) -> Option<&'static str> {
    match id {
        LiveBackgroundId::SeaVilla => Some("sea-villa"),
        LiveBackgroundId::RobotRoom => Some("robot-room"),
        _ => None,
    }
}

/// Pictures a second of every film.
pub const FPS: f64 = 30.0;
/// The most films and lights a room has (the shader has places for these).
pub const MAX_LOOPS: usize = 6;
pub const MAX_LIGHTS: usize = 3;
/// Rows of four numbers a room hands to its shader.
pub const NUMBERS: usize = 10;
/// Strips kept ready, to bridge a busy moment.
const READ_AHEAD: usize = 4;
/// After this many pictures without a reader (a hidden Preview) the films go
/// on where they stopped, instead of running after the clock.
const CATCH_UP: u64 = 8;
/// A decoder that ends is started again this often in a row.
const RESTARTS: u32 = 3;
const RESTART_WAIT: Duration = Duration::from_secs(2);
/// Pictures a decoder gives before its end counts as a new fault: a minute,
/// longer than any film, so that a film broken in the middle ends too.
const HEALTHY: u64 = 60 * 30;
/// The widest strip every graphics chip we support takes.
const MAX_STRIP: u32 = 4096;

/// `room-<name>.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Room {
    pub version: u32,
    /// The picture the films' places are counted in.
    pub size: (u32, u32),
    pub loops: Vec<RoomLoop>,
    #[serde(default)]
    pub lights: Vec<RoomLight>,
}

/// A film and the rectangle it is laid over.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RoomLoop {
    pub file: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub frames: u32,
}

/// A picture of what a light adds, and how strong it is over time.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RoomLight {
    pub file: String,
    pub seconds: f64,
    pub values: Vec<f32>,
}

impl RoomLight {
    /// The light's strength at `seconds`, straight between its values, its
    /// last leading back into its first.
    pub fn strength(&self, seconds: f64) -> f32 {
        let count = self.values.len();
        let at = (seconds / self.seconds).rem_euclid(1.0) * count as f64;
        let index = (at as usize).min(count - 1);
        let (from, to) = (self.values[index], self.values[(index + 1) % count]);
        from + (to - from) * (at - index as f64) as f32
    }
}

impl Room {
    /// Reads the list beside `poster`. The error is for the log.
    pub fn beside(poster: &Path, name: &str) -> Result<Self, String> {
        let path = poster.with_file_name(format!("room-{name}.json"));
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{} can't be read: {error}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let room: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        room.check()?;
        Ok(room)
    }

    fn check(&self) -> Result<(), String> {
        let even = |value: u32| value.is_multiple_of(2);
        let (width, height) = self.size;
        if self.version != 1 || width == 0 || height == 0 {
            return Err("an unknown room list".into());
        }
        if self.loops.is_empty()
            || self.loops.len() > MAX_LOOPS
            || self.lights.len() > MAX_LIGHTS
            || self.strip_size().0 > MAX_STRIP
            || self.strip_size().1 > MAX_STRIP
        {
            return Err("too many or no films or lights".into());
        }
        for film in &self.loops {
            let inside = film.x.checked_add(film.w).is_some_and(|x| x <= width)
                && film.y.checked_add(film.h).is_some_and(|y| y <= height);
            if !inside || film.w == 0 || film.h == 0 || film.frames == 0 {
                return Err(format!("{} has no place in the picture", film.file));
            }
            if !(even(film.w) && even(film.h)) {
                return Err(format!("{} has an odd size", film.file));
            }
        }
        for light in &self.lights {
            if light.values.is_empty() || light.seconds.is_nan() || light.seconds <= 0.0 {
                return Err(format!("{} has no course", light.file));
            }
        }
        let files = self.loops.iter().map(|film| &film.file);
        for file in files.chain(self.lights.iter().map(|light| &light.file)) {
            // Names only: a list never reaches outside its own folder.
            if file.is_empty() || file.contains(['/', '\\', ':']) || file.starts_with('.') {
                return Err("a file name that is none".into());
            }
        }
        Ok(())
    }

    /// The strip: the films side by side, as high as the highest.
    pub fn strip_size(&self) -> (u32, u32) {
        (
            self.loops
                .iter()
                .fold(0, |sum, film| sum.saturating_add(film.w)),
            self.loops.iter().map(|film| film.h).max().unwrap_or(0),
        )
    }

    /// Where each film begins in the strip, from its left.
    pub fn strip_starts(&self) -> Vec<u32> {
        self.loops
            .iter()
            .scan(0, |at, film| {
                let start = *at;
                *at += film.w;
                Some(start)
            })
            .collect()
    }

    /// The strip's bytes: the brightness, then both colours in turn, for
    /// every second pixel of every second row (NV12).
    pub fn strip_bytes(&self) -> usize {
        let (width, height) = self.strip_size();
        width as usize * height as usize * 3 / 2
    }

    /// What `glsl/room.frag` and its ports read behind the first two rows of
    /// `u`: the films' places, their places in the strip, and the lights at
    /// `seconds`. `moving` is whether there is a strip to show.
    pub fn numbers(&self, seconds: f64, moving: bool) -> [[f32; 4]; NUMBERS] {
        let mut rows = [[0.0; 4]; NUMBERS];
        for (index, (film, start)) in self.loops.iter().zip(self.strip_starts()).enumerate() {
            rows[index] = [film.x, film.y, film.w, film.h].map(|value| value as f32);
            rows[MAX_LOOPS + index / 4][index % 4] = start as f32;
        }
        let (width, height) = self.strip_size();
        rows[7][2] = width as f32;
        rows[7][3] = height as f32;
        for (index, light) in self.lights.iter().enumerate() {
            rows[8][index] = light.strength(seconds);
        }
        rows[8][3] = if self.lights.is_empty() { 0.0 } else { 1.0 };
        let films = if moving { self.loops.len() } else { 0 };
        rows[9] = [self.size.0 as f32, self.size.1 as f32, films as f32, 0.0];
        rows
    }

    /// FFmpeg's filters: every film padded to the strip's height, then all
    /// side by side.
    fn filters(&self) -> String {
        let (_, height) = self.strip_size();
        let mut text = String::new();
        let mut names = String::new();
        for (index, film) in self.loops.iter().enumerate() {
            text += &format!(
                "[{index}:v]scale={}:{},pad={}:{height}:0:0,format=yuv420p[p{index}];",
                film.w, film.h, film.w
            );
            names += &format!("[p{index}]");
        }
        if self.loops.len() == 1 {
            text + "[p0]null[strip]"
        } else {
            text + &format!("{names}hstack=inputs={}[strip]", self.loops.len())
        }
    }

    fn decoder(&self, ffmpeg: &str, folder: &Path) -> Command {
        let mut command = Command::new(ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        for film in &self.loops {
            command
                .args(["-threads", "1", "-stream_loop", "-1", "-i"])
                .arg(crate::ffmpeg::ffmpeg_path_arg(&folder.join(&film.file)));
        }
        command
            .args(["-filter_complex_threads", "1", "-filter_complex"])
            .arg(self.filters())
            .args(["-map", "[strip]", "-an", "-r", "30"])
            .args(["-f", "rawvideo", "-pix_fmt", "nv12", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }
}

/// One strip of all films, for the renderers to upload.
#[derive(Debug)]
pub struct Strip {
    pub nv12: Vec<u8>,
    /// Counts up through a room's life: a renderer uploads each one once.
    pub number: u64,
}

/// A picture of the room, top row first.
#[derive(Debug)]
pub struct Picture {
    pub rgba: Vec<u8>,
    pub size: (u32, u32),
}

impl Picture {
    fn open(path: &Path) -> Result<Self, String> {
        let picture = image::ImageReader::open(path)
            .map_err(|error| error.to_string())
            .and_then(|reader| reader.decode().map_err(|error| error.to_string()))
            .map_err(|error| format!("{} can't be read: {error}", path.display()))?
            .into_rgba8();
        Ok(Self {
            size: picture.dimensions(),
            rgba: picture.into_raw(),
        })
    }
}

/// What never changes while a room shows; a renderer uploads it once.
#[derive(Debug)]
pub struct RoomScene {
    pub room: Room,
    pub still: Picture,
    pub lights: Vec<Picture>,
}

impl RoomScene {
    fn beside(poster: &Path, name: &str) -> Result<Self, String> {
        let room = Room::beside(poster, name)?;
        Ok(Self {
            still: Picture::open(poster)?,
            lights: room
                .lights
                .iter()
                .map(|light| Picture::open(&poster.with_file_name(&light.file)))
                .collect::<Result<_, _>>()?,
            room,
        })
    }
}

/// What a renderer draws this tick.
#[derive(Debug, Clone)]
pub struct RoomFrame {
    pub scene: Arc<RoomScene>,
    /// `None` until the first strip has arrived: the still alone.
    pub strip: Option<Arc<Strip>>,
}

impl RoomFrame {
    pub fn uniforms(&self, look: &LiveLook, view: (u32, u32), phase: f64, dim: f32) -> Uniforms {
        let mut out = uniforms(look, view, view, phase, dim);
        let rows = self.scene.room.numbers(phase, self.strip.is_some());
        out[2..2 + NUMBERS].copy_from_slice(&rows);
        out
    }
}

#[derive(Default)]
struct Shelf {
    /// `None` until the room's pictures are read.
    scene: Option<Arc<RoomScene>>,
    ready: VecDeque<Arc<Strip>>,
    shown: Option<Arc<Strip>>,
    /// The instant picture 0 belongs to; set by the first tick that asks.
    start: Option<Instant>,
    /// Buffers of strips nobody holds any more.
    spare: Vec<Vec<u8>>,
    decoder: Option<Child>,
    stopped: bool,
}

struct Shared {
    shelf: StdMutex<Shelf>,
    room_on_shelf: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Shelf> {
        self.shelf
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits for `wait`, or shorter when the room goes. False when it went.
    fn rest(&self, wait: Duration) -> bool {
        let shelf = self.lock();
        let (shelf, _) = self
            .room_on_shelf
            .wait_timeout_while(shelf, wait, |shelf| !shelf.stopped)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !shelf.stopped
    }
}

/// A room's films playing. Dropping it ends its decoder.
pub struct RoomFilms {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for RoomFilms {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("RoomFilms").finish_non_exhaustive()
    }
}

impl RoomFilms {
    /// The room `name`, whose files lie beside `poster`.
    pub fn start(name: &'static str, poster: PathBuf, ffmpeg: String) -> Self {
        let shared = Arc::new(Shared {
            shelf: StdMutex::default(),
            room_on_shelf: Condvar::new(),
        });
        let for_thread = Arc::clone(&shared);
        let started = std::thread::Builder::new()
            .name("videorc-room-films".into())
            .spawn(move || match RoomScene::beside(&poster, name) {
                Ok(scene) => {
                    let scene = Arc::new(scene);
                    for_thread.lock().scene = Some(Arc::clone(&scene));
                    let folder = poster.parent().unwrap_or(Path::new(""));
                    read_films(&for_thread, &scene.room, &ffmpeg, folder);
                }
                Err(error) => tracing::warn!("room {name}: its poster stays: {error}"),
            });
        if let Err(error) = started {
            tracing::warn!("room {name}: no thread, its poster stays: {error}");
        }
        Self { shared }
    }

    /// What to draw at `at`, or `None` while the pictures are read (and for
    /// good when they can't be): the poster shows.
    pub fn frame_at(&self, at: Instant) -> Option<RoomFrame> {
        let scene = self.shared.lock().scene.clone()?;
        let strip = self.picture_at(at);
        Some(RoomFrame { scene, strip })
    }

    /// The strip that is due at `at`, a tick's instant: every leg of a tick
    /// gets the same one. A late one leaves the last where it is; `None`
    /// until the first has arrived (the still shows the same).
    pub fn picture_at(&self, at: Instant) -> Option<Arc<Strip>> {
        let mut guard = self.shared.lock();
        let shelf = &mut *guard;
        // The shelf may be empty for a moment: the shown strip stays.
        let newest = shelf.ready.back().or(shelf.shown.as_ref())?.number;
        let start = *shelf.start.get_or_insert(at);
        // A quarter of a picture early, so that ticks of 30 and of 60 a
        // second never fall on the border between two pictures.
        let due = (at.saturating_duration_since(start).as_secs_f64() * FPS + 0.25) as u64;
        let shown = shelf.shown.as_ref().map(|strip| strip.number);
        let due = if due > newest + CATCH_UP {
            let next = shown.map_or(0, |number| number + 1);
            let back = Duration::from_secs_f64(next as f64 / FPS);
            shelf.start = Some(at.checked_sub(back).unwrap_or(at));
            next
        } else {
            due
        };
        while shelf.ready.front().is_some_and(|strip| strip.number <= due) {
            let next = shelf.ready.pop_front();
            if let Some(old) = std::mem::replace(&mut shelf.shown, next)
                && let Ok(strip) = Arc::try_unwrap(old)
                && shelf.spare.len() < 2
            {
                shelf.spare.push(strip.nv12);
            }
        }
        let strip = shelf.shown.clone();
        drop(guard);
        self.shared.room_on_shelf.notify_all();
        strip
    }
}

impl Drop for RoomFilms {
    fn drop(&mut self) {
        let mut shelf = self.shared.lock();
        shelf.stopped = true;
        // Its own child, never a pattern: a read that hangs ends with it. The
        // reading thread reaps it.
        if let Some(decoder) = shelf.decoder.as_mut() {
            let _ = decoder.kill();
        }
        drop(shelf);
        self.shared.room_on_shelf.notify_all();
    }
}

/// The reading thread: decoder after decoder until the room goes.
fn read_films(shared: &Shared, room: &Room, ffmpeg: &str, folder: &Path) {
    let mut number = 0;
    let mut failures = 0;
    loop {
        let before = number;
        read_decoder(shared, room, ffmpeg, folder, &mut number);
        if shared.lock().stopped {
            return;
        }
        // Films play round and round: an end is always a fault.
        failures = failures_after(failures, number - before);
        if failures > RESTARTS {
            tracing::warn!("room films: FFmpeg gives no pictures, the room stands still");
            return;
        }
        if !shared.rest(RESTART_WAIT) {
            return;
        }
    }
}

fn failures_after(failures: u32, pictures: u64) -> u32 {
    if pictures >= HEALTHY { 1 } else { failures + 1 }
}

fn read_decoder(shared: &Shared, room: &Room, ffmpeg: &str, folder: &Path, number: &mut u64) {
    // The room may have gone while its pictures were read.
    if shared.lock().stopped {
        return;
    }
    let mut child = match spawn_owned_std(&mut room.decoder(ffmpeg, folder)) {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!("room films: FFmpeg did not start: {error}");
            return;
        }
    };
    let pipe = child.stdout.take();
    {
        let mut shelf = shared.lock();
        shelf.decoder = Some(child);
        if shelf.stopped {
            drop(shelf);
            end_decoder(shared);
            return;
        }
    }
    if let Some(mut pipe) = pipe {
        while let Some(mut nv12) = next_buffer(shared, room.strip_bytes()) {
            if pipe.read_exact(&mut nv12).is_err() {
                break;
            }
            let strip = Arc::new(Strip {
                nv12,
                number: *number,
            });
            *number += 1;
            shared.lock().ready.push_back(strip);
        }
    }
    end_decoder(shared);
}

/// A buffer once a strip is wanted; `None` when the room went.
fn next_buffer(shared: &Shared, bytes: usize) -> Option<Vec<u8>> {
    let shelf = shared.lock();
    let mut shelf = shared
        .room_on_shelf
        .wait_while(shelf, |shelf| {
            !shelf.stopped && shelf.ready.len() >= READ_AHEAD
        })
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if shelf.stopped {
        return None;
    }
    let spare = shelf.spare.pop();
    // A new one is made without the lock: a tick may be asking.
    drop(shelf);
    Some(spare.unwrap_or_else(|| vec![0; bytes]))
}

fn end_decoder(shared: &Shared) {
    let decoder = shared.lock().decoder.take();
    if let Some(mut decoder) = decoder {
        let _ = decoder.kill();
        let _ = decoder.wait();
    }
}

/// One small room that every renderer has to draw the same.
#[cfg(test)]
pub mod for_tests {
    use super::*;

    pub const SIZE: (u32, u32) = (256, 128);

    /// A green still; a red film in the upper right corner, which touches two
    /// edges of the picture, and a blue one in the lower left; one grey light.
    pub fn frame(moving: bool) -> RoomFrame {
        let room = Room::parse(
            r#"{"version":1,"size":[256,128],"loops":[
            {"file":"a.mp4","x":128,"y":0,"w":128,"h":64,"frames":2},
            {"file":"b.mp4","x":0,"y":64,"w":64,"h":64,"frames":2}],
            "lights":[{"file":"l.webp","seconds":2,"values":[0.5,0.5]}]}"#,
        )
        .unwrap();
        let (width, height) = room.strip_size();
        assert_eq!((width, height), (192, 64));
        let red_or_blue = |x: u32, red: [u8; 3], blue: [u8; 3]| if x < 128 { red } else { blue };
        let (red, blue) = ([63, 102, 240], [32, 240, 118]);
        let mut nv12 = Vec::with_capacity(room.strip_bytes());
        for at in 0..width * height {
            nv12.push(red_or_blue(at % width, red, blue)[0]);
        }
        for at in 0..width * height / 4 {
            let [_, u, v] = red_or_blue(at % (width / 2) * 2, red, blue);
            nv12.extend([u, v]);
        }
        let flat = |size: (u32, u32), colour: [u8; 4]| Picture {
            rgba: colour.repeat((size.0 * size.1) as usize),
            size,
        };
        RoomFrame {
            scene: Arc::new(RoomScene {
                room,
                still: flat(SIZE, [0, 128, 0, 255]),
                lights: vec![flat((32, 16), [64, 64, 64, 255])],
            }),
            strip: moving.then(|| Arc::new(Strip { nv12, number: 0 })),
        }
    }

    /// `bgra` is the room at [`SIZE`], top row first.
    pub fn check(bgra: &[u8], moving: bool) {
        assert_eq!(bgra.len(), (SIZE.0 * SIZE.1 * 4) as usize);
        let still = [44, 135, 44];
        let (red, blue) = if moving {
            ([255, 44, 44], [44, 44, 255])
        } else {
            (still, still)
        };
        for (what, (x, y), expected) in [
            ("the still", (60, 20), still),
            ("the still, lower right", (250, 120), still),
            ("the red film", (192, 32), red),
            ("the red film at the picture's corner", (255, 0), red),
            ("the blue film", (32, 96), blue),
            ("the blue film at the picture's corner", (0, 127), blue),
        ] {
            let at = ((y * SIZE.0 + x) * 4) as usize;
            let seen = [bgra[at + 2], bgra[at + 1], bgra[at]];
            let off = (0..3).map(|c| u8::abs_diff(seen[c], expected[c])).max();
            assert!(off <= Some(3), "{what}: {seen:?} instead of {expected:?}");
        }
        // The red film grows out of the still, pixel by pixel.
        let reds: Vec<u8> = (128..148)
            .map(|x| bgra[((32 * SIZE.0 + x) * 4 + 2) as usize])
            .collect();
        if moving {
            assert!(reds.windows(2).all(|pair| pair[0] <= pair[1]), "{reds:?}");
            assert!(reds[0] < 90 && reds[19] > 250, "{reds:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"version":1,"name":"test","size":[1920,1080],"fps":30,
        "still":"room-test.webp","loops":[
        {"file":"room-test-arm.mp4","x":1328,"y":216,"w":592,"h":624,"frames":600},
        {"file":"room-test-carrier.mp4","x":240,"y":792,"w":608,"h":288,"frames":510}],
        "lights":[{"file":"room-test-evening.webp","seconds":8,"values":[0,1]}]}"#;

    fn room() -> Room {
        Room::parse(LIST).unwrap()
    }

    fn films() -> RoomFilms {
        RoomFilms {
            shared: Arc::new(Shared {
                shelf: StdMutex::default(),
                room_on_shelf: Condvar::new(),
            }),
        }
    }

    fn shelve(films: &RoomFilms, numbers: std::ops::Range<u64>) {
        let mut shelf = films.shared.lock();
        shelf.ready.extend(numbers.map(|number| {
            Arc::new(Strip {
                nv12: vec![number as u8],
                number,
            })
        }));
    }

    fn number_at(films: &RoomFilms, at: Instant) -> Option<u64> {
        films.picture_at(at).map(|strip| strip.number)
    }

    #[test]
    fn the_strip_lays_the_films_side_by_side() {
        let room = room();
        assert_eq!(room.strip_size(), (1200, 624));
        assert_eq!(room.strip_starts(), [0, 592]);
        assert_eq!(room.strip_bytes(), 1200 * 624 * 3 / 2);
        assert_eq!(
            room.filters(),
            "[0:v]scale=592:624,pad=592:624:0:0,format=yuv420p[p0];\
             [1:v]scale=608:288,pad=608:624:0:0,format=yuv420p[p1];\
             [p0][p1]hstack=inputs=2[strip]"
        );
    }

    #[test]
    fn a_list_that_breaks_a_rule_is_refused() {
        for (from, to) in [
            ("\"version\":1", "\"version\":2"),
            ("\"x\":1328", "\"x\":1330"),
            ("\"x\":1328", "\"x\":4294967295"),
            ("\"w\":608", "\"w\":607"),
            ("\"frames\":510", "\"frames\":0"),
            ("\"seconds\":8", "\"seconds\":0"),
            ("[0,1]", "[]"),
            ("room-test-arm.mp4", "../arm.mp4"),
            ("room-test-arm.mp4", "C:arm.mp4"),
        ] {
            assert!(LIST.contains(from), "{from}");
            assert!(Room::parse(&LIST.replacen(from, to, 1)).is_err(), "{to}");
        }
    }

    #[test]
    fn a_strip_is_never_higher_than_a_picture_may_be() {
        let high =
            LIST.replacen("[1920,1080]", "[1920,9000]", 1)
                .replacen("\"h\":624", "\"h\":8000", 1);
        assert!(Room::parse(&high).is_err());
    }

    #[test]
    fn a_film_that_breaks_in_the_middle_ends_the_tries() {
        // It gives 20 s of pictures each time, then FFmpeg ends.
        let mut failures = 0;
        for _ in 0..=RESTARTS {
            failures = failures_after(failures, 600);
        }
        assert!(failures > RESTARTS);
        // After a long healthy run an end is the first fault again.
        assert_eq!(failures_after(RESTARTS, HEALTHY), 1);
    }

    #[test]
    fn the_shader_gets_every_place_and_the_lights() {
        let rows = room().numbers(2.0, true);
        assert_eq!(rows[0], [1328.0, 216.0, 592.0, 624.0]);
        assert_eq!(rows[1], [240.0, 792.0, 608.0, 288.0]);
        assert_eq!(rows[2], [0.0; 4]);
        assert_eq!(rows[6], [0.0, 592.0, 0.0, 0.0]);
        assert_eq!(rows[7], [0.0, 0.0, 1200.0, 624.0]);
        assert_eq!(rows[8], [0.5, 0.0, 0.0, 1.0]);
        assert_eq!(rows[9], [1920.0, 1080.0, 2.0, 0.0]);
        // Without a strip the still and its lights are the whole room.
        assert_eq!(room().numbers(2.0, false)[9][2], 0.0);
    }

    #[test]
    fn a_light_swells_evenly_and_leads_back_into_its_start() {
        let room = room();
        let light = &room.lights[0];
        for (seconds, strength) in [(0.0, 0.0), (2.0, 0.5), (4.0, 1.0), (6.0, 0.5), (8.0, 0.0)] {
            assert!((light.strength(seconds) - strength).abs() < 1e-6);
            assert!((light.strength(seconds + 80.0) - strength).abs() < 1e-6);
        }
    }

    #[test]
    fn every_tick_of_30_shows_the_next_picture_and_of_60_each_one_twice() {
        for (rate, repeats) in [(30, 1_u32), (60, 2)] {
            let films = films();
            shelve(&films, 0..40);
            let start = Instant::now();
            for tick in 0..60 {
                // Ticks come up to 5 ms late.
                let late = if tick == 0 {
                    0.0
                } else {
                    f64::from(tick % 6) * 0.001
                };
                let at = start + Duration::from_secs_f64(f64::from(tick) / f64::from(rate) + late);
                assert_eq!(
                    number_at(&films, at),
                    Some(u64::from(tick / repeats)),
                    "{rate}"
                );
                // A second leg of the same tick gets the same picture.
                assert_eq!(number_at(&films, at), Some(u64::from(tick / repeats)));
                if tick / repeats == 38 {
                    break;
                }
            }
        }
    }

    #[test]
    fn a_late_decoder_leaves_the_last_picture_and_then_keeps_time() {
        let films = films();
        let start = Instant::now();
        let at = |picture: u32| start + Duration::from_secs(1) * picture / 30;
        assert_eq!(number_at(&films, start), None);
        shelve(&films, 0..2);
        assert_eq!(number_at(&films, at(0)), Some(0));
        assert_eq!(number_at(&films, at(1)), Some(1));
        // The shelf is empty: picture 1 stays, it never vanishes.
        assert_eq!(number_at(&films, at(2)), Some(1));
        shelve(&films, 2..6);
        assert_eq!(number_at(&films, at(4)), Some(4));
    }

    #[test]
    fn after_a_pause_the_films_go_on_where_they_stopped() {
        let films = films();
        let start = Instant::now();
        shelve(&films, 0..4);
        assert_eq!(number_at(&films, start), Some(0));
        let later = start + Duration::from_secs(3600);
        assert_eq!(number_at(&films, later), Some(1));
        assert_eq!(
            number_at(&films, later + Duration::from_secs(1) / 30),
            Some(2)
        );
    }

    #[test]
    fn a_room_without_its_files_gives_nothing_to_draw() {
        let folder = crate::test_temp_dir::TestTempDir::new("room-none");
        let films = RoomFilms::start("test", folder.join("live-test-day.webp"), "none".into());
        let waited = Instant::now();
        while Arc::strong_count(&films.shared) > 1 {
            assert!(
                waited.elapsed() < Duration::from_secs(5),
                "the reader stayed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(films.frame_at(Instant::now()).is_none());
    }

    /// Two real films of different lengths through the real FFmpeg: they
    /// repeat exactly, a pause stops the reading, and the drop ends FFmpeg.
    #[test]
    fn real_films_repeat_exactly_and_end_with_the_room() {
        let Some(ffmpeg) = crate::ffmpeg::for_tests::real_ffmpeg() else {
            return;
        };
        let folder = crate::test_temp_dir::TestTempDir::new("room-films");
        for (file, size, frames) in [("a.mp4", "64x48", 7), ("b.mp4", "32x32", 5)] {
            let made = Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("testsrc2=size={size}:rate=30"))
                .args(["-frames:v", &frames.to_string(), "-pix_fmt", "yuv420p"])
                .args(["-c:v", "mpeg4", "-q:v", "2"])
                .arg(folder.join(file))
                .status()
                .unwrap();
            assert!(made.success());
        }
        let list = r#"{"version":1,"size":[128,64],"loops":[
            {"file":"a.mp4","x":0,"y":0,"w":64,"h":48,"frames":7},
            {"file":"b.mp4","x":64,"y":0,"w":32,"h":32,"frames":5}],
            "lights":[{"file":"lamp.webp","seconds":2,"values":[0,1]}]}"#;
        std::fs::write(folder.join("room-test.json"), list).unwrap();
        let bytes = Room::parse(list).unwrap().strip_bytes();
        let poster = folder.join("live-test-day.webp");
        for (path, size) in [(&poster, (128, 64)), (&folder.join("lamp.webp"), (8, 4))] {
            image::RgbaImage::from_pixel(size.0, size.1, image::Rgba([9, 80, 200, 255]))
                .save(path)
                .unwrap();
        }
        let films = RoomFilms::start("test", poster, ffmpeg);
        let start = Instant::now();
        let scene = loop {
            assert!(start.elapsed() < Duration::from_secs(30), "too slow");
            match films.frame_at(start) {
                Some(frame) => break frame.scene,
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        assert_eq!(scene.still.size, (128, 64));
        assert_eq!(scene.still.rgba[..4], [9, 80, 200, 255]);
        assert_eq!(scene.lights[0].size, (8, 4));
        let mut strips: Vec<Arc<Strip>> = Vec::new();
        while strips.len() < 71 {
            assert!(start.elapsed() < Duration::from_secs(30), "too slow");
            // The tick's instant runs on by one picture for each one read.
            let at = start + Duration::from_secs(1) * strips.len() as u32 / 30;
            match films.picture_at(at) {
                Some(strip) if strip.number == strips.len() as u64 => strips.push(strip),
                _ => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        assert_eq!(strips[0].nv12.len(), bytes);
        assert_ne!(strips[0].nv12, strips[1].nv12);
        for number in 0..36 {
            assert_eq!(strips[number].nv12, strips[number + 35].nv12, "{number}");
        }
        // Nobody asks: the shelf fills up and stays as it is.
        std::thread::sleep(Duration::from_millis(200));
        let newest = |films: &RoomFilms| films.shared.lock().ready.back().map(|strip| strip.number);
        let full = newest(&films);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(newest(&films), full);
        assert_eq!(films.shared.lock().ready.len(), READ_AHEAD);
        let shared = Arc::clone(&films.shared);
        drop(films);
        let gone = Instant::now();
        while Arc::strong_count(&shared) > 1 {
            assert!(gone.elapsed() < Duration::from_secs(5), "the reader stayed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(shared.lock().decoder.is_none());
    }
}

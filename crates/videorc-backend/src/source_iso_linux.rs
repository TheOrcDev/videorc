//! Plan 279 M12: separate source recordings on Linux.
//!
//! Every separate file has an FFmpeg of its own that encodes raw pictures from
//! that file's compositor leg (`h264_vaapi` under the render-node policy and
//! quarantine, `libopenh264` otherwise).
//!
//! The rule above all: a separate file never shortens, slows or stops the main
//! recording. So the files only follow it. Combined takes the path it takes
//! with the setting off (no start barrier, no shared batches, its own Stop),
//! and a file's writer starts from Combined's epoch:
//!
//! - Encoders open one after the other, Combined's first, then the files in
//!   their order. Record waits for none of them: the pictures a file owes
//!   meanwhile wait in its queue.
//! - A file's time is its frame count (`k / fps`), so a tick is never skipped.
//!   Past the queue's memory cap the last picture repeats.
//! - A file whose encoder can't keep up ends alone, with what it recorded. When
//!   Combined itself misses pictures, files end one at a time, the last camera
//!   first (plan 200 D1). A file whose encoder can't open is left out.

use anyhow::{Context, Result, bail};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::compositor::source_iso_batch::{
    CAMERA, SCREEN, SourceIsoBatchStore, source_iso_frame_boundary,
};
use crate::compositor::{CompositorFrameExportHandle, CompositorFrameStore, CompositorPixelFormat};
use crate::ffmpeg_input_queue::input_thread_queue_size;
use crate::frame_store::FrameHandle;
use crate::protocol::VideoSettings;
use crate::recording::{
    FfmpegH264Platform, ResolvedFfmpegH264Encoder, append_h264_device_args,
    append_h264_encoding_args_for_platform, bridge_ffmpeg_base_args,
};
use crate::session_epoch::SessionEpoch;
use crate::source_iso::{RecordingRole, SourceIsoFile, append_iso_audio_output_args};

type Picture = FrameHandle<CompositorPixelFormat, CompositorFrameExportHandle>;

/// FFmpeg prints one such line per picture as it goes into an open encoder.
const ENCODER_TOOK_PICTURE: &str = "videorc-iso-in=";
/// FFmpeg's own line when an encoder can't open, whatever the driver said.
const ENCODER_DID_NOT_OPEN: &str = "Error while opening encoder";
/// Pictures one file may hold while its encoder is behind: 1.4 s of 1080p30.
const OWED_BYTES: usize = 128 * 1024 * 1024;
/// How long one file's encoder holds up the next file's.
const TURN_LIMIT: Duration = Duration::from_secs(2);
/// An encoder that has not opened by then never will.
const OPEN_LIMIT: Duration = Duration::from_secs(5);
/// A file this far behind real time has to catch up. Its lag costs Combined
/// nothing, so neither a late start nor one pause is a reason to end it: it ends
/// when it falls back further than it began ([`LOSES`] in [`LOSES_HOLD`]), or
/// has gained nothing after [`GAINS_HOLD`].
const BEHIND: Duration = Duration::from_secs(1);
const LOSES: Duration = Duration::from_millis(70);
const LOSES_HOLD: Duration = Duration::from_secs(1);
const GAINS_HOLD: Duration = Duration::from_secs(3);
/// What a file may still write after Stop before it ends short.
const STOP_DRAIN: Duration = Duration::from_secs(2);
/// A picture half written when its file ends: FFmpeg gets this long to take it.
const LAST_PICTURE: Duration = Duration::from_millis(500);
const PACE_CHECK: Duration = Duration::from_millis(100);
/// Combined is in trouble when a fifth of a second's pictures are not new, two
/// seconds in a row. Its first seconds don't count: encoders are opening.
const MAIN_WINDOW: Duration = Duration::from_secs(1);
const MAIN_BAD_WINDOWS: u32 = 2;
const MAIN_SETTLES: Duration = Duration::from_secs(3);
const PIPE_BYTES: libc::c_int = 1024 * 1024;
const RAW_INPUT_QUEUE_FRAMES: u32 = 2;

/// What the files need to know about the main recording.
pub(crate) struct MainRecording {
    /// Its encoder is open.
    pub encodes: Box<dyn Fn() -> bool + Send + Sync>,
    /// How long after its sound its first picture was shown.
    pub picture_age: Box<dyn Fn() -> Duration + Send + Sync>,
    /// Ticks so far that carried no new picture.
    pub missed_ticks: Box<dyn Fn() -> u64 + Send + Sync>,
}

/// One take's separate files, in the order their encoders open.
pub(crate) struct LinuxFiles {
    fps: u32,
    epoch: Arc<SessionEpoch>,
    main: OnceLock<MainRecording>,
    files: Vec<Arc<FileState>>,
    batches: Arc<SourceIsoBatchStore>,
    pace: Mutex<Pace>,
    owed_bytes: usize,
}

struct FileState {
    file: SourceIsoFile,
    turn_at: OnceLock<Instant>,
    encoder_open: AtomicBool,
    encoder_refused: AtomicBool,
    /// The instant the file ends at, and the frames it has there.
    end: Mutex<Option<(Instant, u64)>>,
    /// It has to give way: what is written stays, what is owed goes.
    gives_way: AtomicBool,
    abort: AtomicBool,
    done: AtomicBool,
    owed_ticks: AtomicU64,
    written: AtomicU64,
    failure: Mutex<Option<String>>,
}

#[derive(Default)]
struct Pace {
    checked_at: Option<Instant>,
    lags: Vec<Lag>,
    /// Combined's current window: its start and the missed ticks by then.
    main: Option<(Instant, u64)>,
    main_bad_windows: u32,
}

/// How far one file is behind.
#[derive(Default, Clone)]
struct Lag {
    /// When its encoder opened.
    at_start: Option<Duration>,
    /// Since when it has been [`BEHIND`], and by how much then.
    since: Option<(Instant, Duration)>,
}

impl std::fmt::Debug for LinuxFiles {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LinuxFiles")
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

fn batch_role(file: SourceIsoFile) -> usize {
    match file.role {
        RecordingRole::Camera => CAMERA + file.camera,
        _ => SCREEN,
    }
}

impl FileState {
    fn new(file: SourceIsoFile) -> Self {
        Self {
            file,
            turn_at: OnceLock::new(),
            encoder_open: AtomicBool::new(false),
            encoder_refused: AtomicBool::new(false),
            end: Mutex::new(None),
            gives_way: AtomicBool::new(false),
            abort: AtomicBool::new(false),
            done: AtomicBool::new(false),
            owed_ticks: AtomicU64::new(0),
            written: AtomicU64::new(0),
            failure: Mutex::new(None),
        }
    }

    fn end(&self) -> Option<(Instant, u64)> {
        *self.end.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn records(&self) -> bool {
        !self.done.load(Ordering::Acquire)
            && !self.gives_way.load(Ordering::Acquire)
            && !self.abort.load(Ordering::Acquire)
            && !self.encoder_refused.load(Ordering::Acquire)
            && self.end().is_none()
    }

    /// The next file's encoder may open.
    fn turn_is_over(&self, now: Instant) -> bool {
        self.encoder_open.load(Ordering::Acquire)
            || !self.records()
            || self
                .turn_at
                .get()
                .is_some_and(|at| now.saturating_duration_since(*at) >= TURN_LIMIT)
    }
}

impl LinuxFiles {
    pub fn new(
        files: impl Iterator<Item = SourceIsoFile>,
        fps: u32,
        epoch: Arc<SessionEpoch>,
        batches: Arc<SourceIsoBatchStore>,
    ) -> Arc<Self> {
        let files: Vec<_> = files.map(|file| Arc::new(FileState::new(file))).collect();
        Arc::new(Self {
            fps: fps.max(1),
            epoch,
            main: OnceLock::new(),
            pace: Mutex::new(Pace {
                lags: vec![Lag::default(); files.len()],
                ..Pace::default()
            }),
            files,
            batches,
            owed_bytes: OWED_BYTES,
        })
    }

    /// Combined records: the files may open their encoders after it.
    pub fn follow(&self, main: MainRecording) {
        let _ = self.main.set(main);
    }

    fn may_open(&self, place: usize, now: Instant) -> bool {
        self.main.get().is_some_and(|main| (main.encodes)())
            && self.files[..place]
                .iter()
                .all(|file| file.turn_is_over(now))
    }

    /// This file could not start, so the take goes without it.
    pub fn leave_out(&self, file: SourceIsoFile) {
        if let Some(state) = self.files.iter().find(|state| state.file == file) {
            state.abort.store(true, Ordering::Release);
            self.batches.retire(batch_role(file), None);
        }
    }

    /// Ends one file so the others keep up; its compositor leg stops with it.
    fn give_up(&self, place: usize) {
        let file = &self.files[place];
        file.gives_way.store(true, Ordering::Release);
        self.batches.retire(batch_role(file.file), None);
    }

    /// Whether a file has to end. Every file's supervisor asks; the first one
    /// after [`PACE_CHECK`] answers for all.
    pub fn check_pace(&self, now: Instant) {
        let (Some(epoch), Some(main)) = (self.epoch.get(), self.main.get()) else {
            return;
        };
        let mut pace = self.pace.lock().unwrap_or_else(|p| p.into_inner());
        if pace
            .checked_at
            .is_some_and(|at| now.saturating_duration_since(at) < PACE_CHECK)
        {
            return;
        }
        pace.checked_at = Some(now);
        for (place, file) in self.files.iter().enumerate() {
            if !file.records() {
                continue;
            }
            if !file.encoder_open.load(Ordering::Acquire) {
                let late = |at: &Instant| now.saturating_duration_since(*at) >= OPEN_LIMIT;
                if file.turn_at.get().is_some_and(late) {
                    file.encoder_refused.store(true, Ordering::Release);
                }
                continue;
            }
            let owed = file.owed_ticks.load(Ordering::Acquire);
            let lag = Duration::from_secs_f64(owed as f64 / f64::from(self.fps));
            if pace.lags[place].lost(lag, now) {
                tracing::warn!(
                    file = file.file.slug(),
                    lag_ms = lag.as_millis() as u64,
                    "a separate source file ended: its encoder can't keep up"
                );
                self.give_up(place);
            }
        }
        if now.saturating_duration_since(*epoch) < MAIN_SETTLES {
            return;
        }
        let missed = (main.missed_ticks)();
        let (since, before) = *pace.main.get_or_insert((now, missed));
        let window = now.saturating_duration_since(since);
        if window < MAIN_WINDOW {
            return;
        }
        pace.main = Some((now, missed));
        let ticks = window.as_secs_f64() * f64::from(self.fps);
        if (missed.saturating_sub(before) as f64) < ticks / 5.0 {
            pace.main_bad_windows = 0;
            return;
        }
        pace.main_bad_windows += 1;
        if pace.main_bad_windows < MAIN_BAD_WINDOWS {
            return;
        }
        pace.main_bad_windows = 0;
        if let Some(place) = self.files.iter().rposition(|file| file.records()) {
            tracing::warn!(
                file = self.files[place].file.slug(),
                missed_ticks = missed - before,
                "a separate source file ended so the main recording keeps up"
            );
            self.give_up(place);
        }
    }
}

impl Lag {
    /// The file's encoder is too slow to ever catch up.
    fn lost(&mut self, lag: Duration, now: Instant) -> bool {
        let at_start = *self.at_start.get_or_insert(lag);
        if lag < BEHIND {
            self.since = None;
            return false;
        }
        let (since, before) = *self.since.get_or_insert((now, lag));
        let held = now.saturating_duration_since(since);
        if held >= GAINS_HOLD {
            self.since = Some((now, lag));
            return lag >= before;
        }
        held >= LOSES_HOLD && lag > at_start && lag >= before + LOSES
    }
}

/// The pictures a file still has to write, in order.
struct Owed<P> {
    entries: VecDeque<(P, usize, u64)>,
    ticks: u64,
    bytes: usize,
    cap: usize,
}

impl<P> Owed<P> {
    fn new(cap: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            ticks: 0,
            bytes: 0,
            cap,
        }
    }

    /// One more tick. `picture` is `None` when it is the last one's again; past
    /// the cap the last one repeats too, and the answer is `false`: this picture
    /// is still to come. No tick is ever left out.
    fn push(&mut self, picture: Option<P>, bytes: usize) -> bool {
        self.ticks += 1;
        let full = self.bytes + bytes > self.cap;
        match (self.entries.back_mut(), picture) {
            (Some(last), None) => last.2 += 1,
            (Some(last), Some(_)) if full => {
                last.2 += 1;
                return false;
            }
            (_, Some(picture)) => {
                self.entries.push_back((picture, bytes, 1));
                self.bytes += bytes;
            }
            (None, None) => unreachable!("an empty queue is given a picture"),
        }
        true
    }

    fn front(&self) -> Option<&P> {
        self.entries.front().map(|(picture, ..)| picture)
    }

    /// The front picture is written once.
    fn wrote(&mut self) {
        let Some(front) = self.entries.front_mut() else {
            return;
        };
        self.ticks -= 1;
        front.2 -= 1;
        if front.2 == 0 {
            self.bytes -= front.1;
            self.entries.pop_front();
        }
    }
}

/// A file's writer as its supervisor holds it.
#[derive(Debug)]
pub(crate) struct LinuxFileWriter {
    files: Arc<LinuxFiles>,
    place: usize,
    thread: Option<JoinHandle<()>>,
}

impl LinuxFileWriter {
    pub fn start(
        files: Arc<LinuxFiles>,
        file: SourceIsoFile,
        store: CompositorFrameStore,
        (width, height): (u32, u32),
        fifo: PathBuf,
    ) -> Result<Self> {
        let place = files
            .files
            .iter()
            .position(|state| state.file == file)
            .context("The take has no such separate file")?;
        let writer = {
            let files = files.clone();
            std::thread::Builder::new()
                .name(format!("videorc-iso-{}", file.slug()))
                .spawn(move || {
                    let state = files.files[place].clone();
                    if let Err(error) = write_file(&files, place, &store, (width, height), &fifo) {
                        *state.failure.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(error.to_string());
                    }
                    files.batches.retire(batch_role(state.file), None);
                    state.done.store(true, Ordering::Release);
                })
                .context("Could not start a separate file's writer")?
        };
        Ok(Self {
            files,
            place,
            thread: Some(writer),
        })
    }

    fn state(&self) -> &Arc<FileState> {
        &self.files.files[self.place]
    }

    pub fn files(&self) -> &Arc<LinuxFiles> {
        &self.files
    }

    /// What reads this file's FFmpeg log.
    pub fn log_reader(&self) -> impl Fn(&str) + Send + Sync + 'static {
        let state = self.state().clone();
        move |line| {
            if line.contains(ENCODER_TOOK_PICTURE) {
                state.encoder_open.store(true, Ordering::Release);
            } else if line.contains(ENCODER_DID_NOT_OPEN) {
                state.encoder_refused.store(true, Ordering::Release);
            }
        }
    }

    /// The computer has no encoder for this file.
    pub fn refused(&self) -> bool {
        self.state().encoder_refused.load(Ordering::Acquire)
            && !self.state().encoder_open.load(Ordering::Acquire)
    }

    pub fn failure(&self) -> Option<String> {
        let failure = self.state().failure.lock();
        failure.unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The take ended before the file had a picture.
    pub fn wrote_nothing(&self) -> bool {
        let state = self.state();
        state.done.load(Ordering::Acquire) && state.written.load(Ordering::Acquire) == 0
    }

    /// The frames of a file that had to give way, once it has closed.
    pub fn gave_way(&self) -> Option<u64> {
        let state = self.state();
        (state.done.load(Ordering::Acquire) && state.gives_way.load(Ordering::Acquire))
            .then(|| state.written.load(Ordering::Acquire))
    }

    /// The file ends at `boundary`: it still writes what it owes up to there.
    pub fn stop_at(&self, boundary: Instant) {
        let epoch = self.files.epoch.get().copied().unwrap_or(boundary);
        let nanos = boundary.saturating_duration_since(epoch).as_nanos();
        let frames = (nanos * u128::from(self.files.fps)).div_ceil(1_000_000_000) as u64;
        let end = &self.state().end;
        end.lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert((boundary, frames));
    }

    /// The file ends now, wherever it is.
    pub fn stop(&self) {
        self.state().abort.store(true, Ordering::Release);
    }

    /// Joins a writer that ends by itself: [`STOP_DRAIN`] bounds it.
    pub fn join(&mut self) {
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            *self
                .state()
                .failure
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some("the writer stopped".into());
        }
    }
}

impl Drop for LinuxFileWriter {
    fn drop(&mut self) {
        self.stop();
    }
}

fn write_file(
    files: &LinuxFiles,
    place: usize,
    store: &CompositorFrameStore,
    (width, height): (u32, u32),
    fifo_path: &Path,
) -> std::io::Result<()> {
    let state = &files.files[place];
    let luma = width as usize * height as usize;
    let byte_len = luma + luma / 2;
    // Until its source has a picture, a file is dark.
    let mut dark = Vec::new();
    // Where the picture of the file's first tick was shown.
    let start = loop {
        if state.abort.load(Ordering::Acquire) || state.end().is_some() {
            return Ok(());
        }
        if let (Some(epoch), Some(main)) = (files.epoch.get(), files.main.get()) {
            break *epoch + (main.picture_age)();
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let due_at = |tick: u64| source_iso_frame_boundary(start, files.fps, tick);
    let half_a_tick = due_at(1).saturating_duration_since(start) / 2;
    // A picture belongs to the tick it was shown nearest to, as in Combined.
    let shown_by = |frame: &Picture, tick: u64| {
        let shown_at = frame.metadata.presentation_at();
        shown_at.unwrap_or(frame.captured_at) + half_a_tick >= due_at(tick)
    };
    let mut owed: Owed<Option<Picture>> = Owed::new(files.owed_bytes);
    let mut last: Option<Picture> = None;
    let mut taken = 0_u64;
    let mut written = 0_u64;
    let mut offset = 0;
    let mut fifo: Option<File> = None;
    let mut pause = Duration::from_micros(500);
    let mut must_end_by = None;
    loop {
        let now = Instant::now();
        if state.abort.load(Ordering::Acquire) {
            return Ok(());
        }
        let end = state.end();
        // A picture already half in the pipe is finished, past the end too.
        let begun = written + u64::from(offset > 0);
        let end_tick = end.map_or(u64::MAX, |(_, frames)| frames.max(begun));
        if end.is_some_and(|(at, _)| now >= at + STOP_DRAIN) && written < end_tick {
            state.gives_way.store(true, Ordering::Release);
        }
        if state.gives_way.load(Ordering::Acquire) {
            if offset == 0 {
                return Ok(());
            }
            if now >= *must_end_by.get_or_insert(now + LAST_PICTURE) {
                return Ok(());
            }
        }

        while taken < end_tick && now >= due_at(taken) {
            let latest = store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .latest()
                .filter(|frame| frame.bytes.len() == byte_len)
                // Nothing the source showed after the file's end gets in.
                .filter(|frame| end.is_none_or(|(at, _)| frame.captured_at <= at));
            let new = latest.filter(|frame| {
                last.as_ref()
                    .is_none_or(|last| last.sequence != frame.sequence)
            });
            // The compositor may need a moment more for this tick's picture.
            if now < due_at(taken + 2) && !new.as_ref().is_some_and(|new| shown_by(new, taken)) {
                break;
            }
            // One of a later tick waits for it, unless there is no other.
            let new = new.filter(|new| last.is_none() || !shown_by(new, taken + 1));
            match new {
                // One the full queue has no room for is offered again: the
                // hidden Screen's still must not wait for the picture after it.
                Some(new) => {
                    if owed.push(Some(Some(new.clone())), byte_len) {
                        last = Some(new);
                    }
                }
                None => {
                    let again = owed.entries.is_empty().then(|| last.clone());
                    let bytes = again.iter().flatten().map(|frame| frame.bytes.len()).sum();
                    owed.push(again, bytes);
                }
            }
            taken += 1;
        }
        state.owed_ticks.store(
            owed.ticks.min(end_tick - written.min(end_tick)),
            Ordering::Release,
        );
        if written >= end_tick {
            return Ok(());
        }

        if fifo.is_none() && files.may_open(place, now) {
            let _ = state.turn_at.set(now);
            match std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(fifo_path)
            {
                Ok(file) => {
                    let size =
                        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETPIPE_SZ, PIPE_BYTES) };
                    if size < PIPE_BYTES {
                        pause = Duration::from_micros(50);
                    }
                    fifo = Some(file);
                }
                // FFmpeg is not reading yet.
                Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {}
                Err(error) => return Err(error),
            }
        }
        let mut pipe_is_full = false;
        if let Some(fifo) = fifo.as_mut() {
            while written < end_tick
                && let Some(picture) = owed.front()
            {
                let bytes = match picture {
                    Some(picture) => &picture.bytes,
                    None => {
                        if dark.is_empty() {
                            dark.resize(luma, 16);
                            dark.resize(byte_len, 128);
                        }
                        &dark
                    }
                };
                match fifo.write(&bytes[offset..]) {
                    Ok(count) => offset += count,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        pipe_is_full = true;
                        break;
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
                if offset == byte_len {
                    offset = 0;
                    written += 1;
                    owed.wrote();
                    state.written.store(written, Ordering::Release);
                    if state.gives_way.load(Ordering::Acquire) {
                        break;
                    }
                }
            }
        }
        std::thread::sleep(if pipe_is_full {
            pause
        } else {
            due_at(taken)
                .saturating_duration_since(Instant::now())
                .clamp(Duration::from_millis(1), Duration::from_millis(5))
        });
    }
}

/// The log line for files that OpenH264 encodes because no render node may.
pub(crate) fn software_encoder_log(encoder: &ResolvedFfmpegH264Encoder) -> Option<String> {
    let reason = encoder.fallback_reason.as_deref()?;
    (encoder.platform == FfmpegH264Platform::LinuxSoftware)
        .then(|| format!("The separate files are encoded with libopenh264: {reason}"))
}

/// One separate file's FFmpeg: its sound first, as on macOS and Windows, then
/// raw pictures dated by their count, encoded as Combined's are.
pub(crate) fn file_ffmpeg_args(
    video_fifo: &Path,
    audio_fifo: Option<&Path>,
    video: &VideoSettings,
    role: RecordingRole,
    output_mkv: &Path,
    track_shift_ms: i32,
    encoder: &ResolvedFfmpegH264Encoder,
) -> Result<Vec<String>> {
    let upload = match encoder.platform {
        FfmpegH264Platform::LinuxVaapi => ",format=nv12,hwupload",
        FfmpegH264Platform::LinuxSoftware => "",
        other => bail!("Separate files on Linux need a Linux H.264 encoder, got {other:?}"),
    };
    let mut args = bridge_ffmpeg_base_args();
    append_h264_device_args(&mut args, encoder)?;
    if let Some(path) = audio_fifo {
        args.extend(input_thread_queue_size("1024"));
        args.extend(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"].map(String::from));
        args.push(crate::ffmpeg::ffmpeg_file_path(path));
    }
    args.extend(input_thread_queue_size(RAW_INPUT_QUEUE_FRAMES));
    args.extend(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-video_size"].map(String::from));
    args.push(format!("{}x{}", video.width, video.height));
    args.extend(["-framerate".to_string(), video.fps.to_string()]);
    args.push("-i".to_string());
    args.push(crate::ffmpeg::ffmpeg_file_path(video_fifo));
    let input = usize::from(audio_fifo.is_some());
    args.extend([
        "-filter_complex".to_string(),
        format!(
            "[{input}:v]setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv{upload}[v_main]"
        ),
        "-map".to_string(),
        "[v_main]".to_string(),
    ]);
    append_h264_encoding_args_for_platform(
        &mut args,
        video,
        encoder.platform,
        false,
        encoder.vaapi_arg_profile,
        false,
    );
    args.extend([
        "-stats_enc_pre:v:0".to_string(),
        "pipe:2".to_string(),
        "-stats_enc_pre_fmt:v:0".to_string(),
        format!("{ENCODER_TOOK_PICTURE}{{n}}"),
    ]);
    append_iso_audio_output_args(&mut args, audio_fifo.map(|_| 0), role, track_shift_ms);
    // Small clusters, written at once: a crash costs the file half a second.
    args.extend(
        [
            "-shortest",
            "-f",
            "matroska",
            "-flush_packets",
            "1",
            "-cluster_time_limit",
            "500",
        ]
        .map(String::from),
    );
    args.push(crate::ffmpeg::ffmpeg_file_path(output_mkv));
    Ok(args)
}

#[cfg(test)]
#[path = "source_iso_linux_tests.rs"]
mod tests;

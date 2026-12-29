//! The Library's playback family on Windows and Linux (plan 260, L2): the
//! backend decodes a finished recording with FFmpeg, publishes its frames
//! into the playback's CPU ring (`playback_cpu_ring.rs`, #2031, on #1930's
//! writer) and plays its sound on the platform output the soundboard monitor
//! uses (WASAPI, PipeWire; `sound_monitor::DeviceOutput`). macOS plays it
//! with AVFoundation instead (`playback_avf.rs`): AVPlayer's sound and clock,
//! and IOSurface frames the app leases (`playback.frame.acquire/release`).
//!
//! Methods (`videorc_protocol::playback`): `playback.open {sessionId,
//! maxWidth?, maxHeight?}`, `playback.play`, `playback.pause`,
//! `playback.seek {positionMs}`, `playback.mute {muted}`, `playback.close`
//! and `playback.status`, each answering a [`PlaybackStatus`]. One playback
//! at a time: a second open closes the first. Events: `playback.status` on
//! every change and four times a second while playing; `playback.frameReady`
//! for each frame published.
//!
//! - **The file.** The session's recording, as `resource.admin.
//!   resolve_session_path` resolves it, and only a regular `.mp4` reached
//!   without a symlink whose `moov` is written (Electron's
//!   `inspectSessionMediaFile`); every refusal is typed for the player.
//! - **The picture.** FFmpeg scales to the open's `maxWidth` × `maxHeight`
//!   (1920 × 1080 when absent; aspect kept, never enlarged, even sides) and
//!   writes constant-rate I420, so frame *n* after a seek to *t* is at
//!   *t + n / fps*. The player thread paces frames to the clock and drops the
//!   ones it is late for.
//! - **The sound.** A second FFmpeg writes 48 kHz stereo f32 into a one-second
//!   buffer the output pulls from while playing, with no lock between them;
//!   muted pulls and plays silence. When the sound is not there in time the
//!   output plays silence and later skips as many frames, so that silence
//!   never leaves the sound behind the picture. Time the output device never
//!   asked for (a device that went away and came back) is not made up until
//!   the next seek.
//! - **The clock** is the wall clock from the last play, seek or open.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex as StdMutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use videorc_protocol::playback::{
    PLAYBACK_FRAME_READY_EVENT, PLAYBACK_STATUS_EVENT, PlaybackFrameReady, PlaybackOpenParams,
    PlaybackRefusal, PlaybackState, PlaybackStatus, PlaybackSurface,
};

use crate::compositor::{CompositorFrameStore, CompositorPixelFormat};
use crate::frame_store::FrameStore;
use crate::state::AppState;

/// The decode when the open names no size.
const DEFAULT_MAX: (u32, u32) = (1920, 1080);
/// The status event's rate while playing.
const STATUS_TICK: Duration = Duration::from_millis(250);
/// How long `playback.open` waits for the first frame before it answers.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(5);
const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// The sound buffered ahead of the output (one second).
const AUDIO_BUFFER_FRAMES: usize = AUDIO_SAMPLE_RATE as usize;
/// One stereo frame as the sound decoder writes it: two f32, left first.
const AUDIO_FRAME_BYTES: usize = 8;
/// How long the sound reader waits when the buffer is full.
const AUDIO_FULL_WAIT: Duration = Duration::from_millis(10);
/// Top-level MP4 boxes read while looking for `moov`.
const MAX_TOP_LEVEL_BOXES: usize = 64;

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

// --- the file ---

/// Walks the top-level ISO BMFF boxes (`mp4TopLevelBoxTypes`): their types
/// in order, or `None` when the bytes are not a box sequence. A box that runs
/// past the end (a recorder's open `mdat`) is included and ends the walk.
pub(crate) fn mp4_top_level_box_types(
    mut read: impl FnMut(u64, usize) -> std::io::Result<Vec<u8>>,
    size: u64,
) -> Option<Vec<String>> {
    let mut types = Vec::new();
    let mut offset = 0_u64;
    while offset + 8 <= size && types.len() < MAX_TOP_LEVEL_BOXES {
        let header = read(offset, 16).ok()?;
        if header.len() < 8 {
            return None;
        }
        let size32 = u32::from_be_bytes(header[0..4].try_into().ok()?);
        let kind = &header[4..8];
        if !kind.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
            return None;
        }
        let length = match size32 {
            1 => {
                if header.len() < 16 {
                    return None;
                }
                let large = u64::from_be_bytes(header[8..16].try_into().ok()?);
                if large < 16 {
                    return None;
                }
                large
            }
            0 => size - offset,
            n if n < 8 => return None,
            n => u64::from(n),
        };
        types.push(String::from_utf8_lossy(kind).into_owned());
        if offset.saturating_add(length) > size {
            break;
        }
        offset += length;
    }
    Some(types)
}

/// `inspectSessionMediaFile`: the canonical path of a playable recording,
/// or why it is not one.
pub(crate) fn inspect_file(raw: &Path) -> Result<PathBuf, PlaybackRefusal> {
    if !raw.is_absolute() || raw.components().any(|c| c.as_os_str() == "..") {
        return Err(PlaybackRefusal::NotFound);
    }
    let is_mp4 = |path: &Path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
    };
    if !is_mp4(raw) {
        return Err(PlaybackRefusal::NotMp4);
    }
    let link = std::fs::symlink_metadata(raw).map_err(|_| PlaybackRefusal::NotFound)?;
    if link.file_type().is_symlink() {
        return Err(PlaybackRefusal::NotFound);
    }
    let canonical = std::fs::canonicalize(raw).map_err(|_| PlaybackRefusal::NotFound)?;
    let meta = std::fs::metadata(&canonical).map_err(|_| PlaybackRefusal::NotFound)?;
    if !meta.is_file() {
        return Err(PlaybackRefusal::NotFound);
    }
    if !is_mp4(&canonical) {
        return Err(PlaybackRefusal::NotMp4);
    }
    if meta.len() == 0 {
        return Err(PlaybackRefusal::NotReady);
    }
    let mut file = std::fs::File::open(&canonical).map_err(|_| PlaybackRefusal::NotReady)?;
    let types = mp4_top_level_box_types(
        |offset, length| {
            use std::io::{Seek, SeekFrom};
            file.seek(SeekFrom::Start(offset))?;
            let mut buffer = vec![0; length];
            let mut read = 0;
            while read < length {
                let n = file.read(&mut buffer[read..])?;
                if n == 0 {
                    break;
                }
                read += n;
            }
            buffer.truncate(read);
            Ok(buffer)
        },
        meta.len(),
    );
    if !types.is_some_and(|types| types.iter().any(|kind| kind == "moov")) {
        return Err(PlaybackRefusal::NotReady);
    }
    Ok(canonical)
}

/// The decode size: the file's, fitted inside `max` with its aspect kept,
/// never enlarged, both sides even (I420).
pub(crate) fn fit_size(width: u32, height: u32, max: (u32, u32)) -> (u32, u32) {
    let (width, height) = (width.max(2), height.max(2));
    let scale = (f64::from(max.0) / f64::from(width))
        .min(f64::from(max.1) / f64::from(height))
        .min(1.0);
    let even = |value: f64| ((value.round() as u32) & !1).max(2);
    (
        even(f64::from(width) * scale),
        even(f64::from(height) * scale),
    )
}

/// The probe's facts the player needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Media {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
}

fn probe(file: &Path) -> Result<Media, String> {
    let ffprobe = crate::ffmpeg::ffprobe_path_for(&crate::ffmpeg::default_ffmpeg_path());
    let probe = crate::repair::probe_media(&ffprobe, &crate::ffmpeg::ffmpeg_file_path(file))?;
    let video = probe
        .video
        .as_ref()
        .filter(|video| video.width > 0 && video.height > 0)
        .ok_or_else(|| "The recording has no picture to play.".to_string())?;
    let fps = video
        .avg_fps
        .or(video.nominal_fps)
        .filter(|fps| fps.is_finite() && *fps >= 1.0 && *fps <= 240.0)
        .unwrap_or(30.0);
    let duration = probe
        .format_duration
        .or(video.duration)
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .unwrap_or(0.0);
    Ok(Media {
        duration_ms: (duration * 1000.0).round() as u64,
        width: video.width,
        height: video.height,
        fps,
        has_audio: !probe.audio.is_empty(),
    })
}

// --- the decoders ---

fn ffmpeg_command() -> Command {
    let mut command = Command::new(crate::ffmpeg::default_ffmpeg_path());
    command
        .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn seek_arg(position_ms: u64) -> String {
    format!("{}.{:03}", position_ms / 1000, position_ms % 1000)
}

/// One FFmpeg child, killed and reaped when dropped.
struct Decoder {
    child: Child,
    stdout: ChildStdout,
}

impl Decoder {
    fn spawn(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .spawn()
            .map_err(|error| format!("FFmpeg did not start: {error}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "FFmpeg gave no output pipe.".to_string())?;
        Ok(Self { child, stdout })
    }
}

// A complete I420 frame overwrites every byte. Release the store lock before
// waiting on FFmpeg so the ring can keep reading the last published frame.
fn read_video_pixels(
    reader: &mut impl Read,
    store: &CompositorFrameStore,
    len: usize,
) -> Option<Vec<u8>> {
    let mut bytes = store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .checkout_overwrite_buffer(len);
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The picture from `position_ms`: constant-rate I420 at `size`.
fn video_decoder(
    file: &Path,
    position_ms: u64,
    size: (u32, u32),
    fps: f64,
) -> Result<Decoder, String> {
    let mut command = ffmpeg_command();
    command
        .args(["-ss", &seek_arg(position_ms), "-i"])
        .arg(crate::ffmpeg::ffmpeg_path_arg(file))
        .args([
            "-an",
            "-sn",
            "-vf",
            &format!("scale={}:{}:flags=bilinear,format=yuv420p", size.0, size.1),
            "-r",
            &format!("{fps}"),
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
    Decoder::spawn(command)
}

/// The sound from `position_ms`: 48 kHz stereo f32 little-endian.
fn audio_decoder(file: &Path, position_ms: u64) -> Result<Decoder, String> {
    let mut command = ffmpeg_command();
    command
        .args(["-ss", &seek_arg(position_ms), "-i"])
        .arg(crate::ffmpeg::ffmpeg_path_arg(file))
        .args([
            "-vn",
            "-sn",
            "-ac",
            "2",
            "-ar",
            &AUDIO_SAMPLE_RATE.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ]);
    Decoder::spawn(command)
}

/// The sound between its decoder and the output: a fixed ring of stereo
/// frames that neither side locks. A slot holds a whole frame, so left and
/// right can never swap.
struct SoundRing {
    /// One frame each: left's bits in the high half, right's in the low.
    slots: Box<[AtomicU64]>,
    /// Frames written and taken since the start. The writer alone moves
    /// `written`, the output alone moves `taken`.
    written: AtomicU64,
    taken: AtomicU64,
}

impl SoundRing {
    fn slot(&self, frame: u64) -> &AtomicU64 {
        &self.slots[(frame % self.slots.len() as u64) as usize]
    }
}

/// The ring's one writer and its one reader. Neither can be cloned.
struct SoundWriter(Arc<SoundRing>);
struct SoundReader(Arc<SoundRing>);

fn sound_ring(capacity: usize) -> (SoundWriter, SoundReader) {
    let ring = Arc::new(SoundRing {
        slots: (0..capacity).map(|_| AtomicU64::new(0)).collect(),
        written: AtomicU64::new(0),
        taken: AtomicU64::new(0),
    });
    (SoundWriter(ring.clone()), SoundReader(ring))
}

impl SoundWriter {
    /// Adds the whole frames of `bytes` that fit; answers how many did.
    fn push(&mut self, bytes: &[u8]) -> usize {
        let ring = &*self.0;
        let written = ring.written.load(Ordering::Relaxed);
        // Acquire: the output is done with the slots it gave back.
        let buffered = written - ring.taken.load(Ordering::Acquire);
        let room = ring.slots.len() - buffered as usize;
        let mut at = written;
        for frame in bytes.chunks_exact(AUDIO_FRAME_BYTES).take(room) {
            let side =
                |i: usize| u32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]);
            let bits = (u64::from(side(0)) << 32) | u64::from(side(4));
            ring.slot(at).store(bits, Ordering::Relaxed);
            at += 1;
        }
        // Release: the slots are filled before the output may read them.
        ring.written.store(at, Ordering::Release);
        (at - written) as usize
    }
}

impl SoundReader {
    /// Drops up to `skip` frames, then takes frames into `out` (interleaved
    /// stereo). Answers how many it dropped and how many it took. Nothing is
    /// taken until all of `skip` is dropped.
    fn take(&mut self, skip: u64, out: &mut [f32]) -> (u64, usize) {
        let ring = &*self.0;
        let taken = ring.taken.load(Ordering::Relaxed);
        // One look for both steps: sound that arrives in between must not
        // play while frames are still to be dropped.
        let ready = ring.written.load(Ordering::Acquire) - taken;
        let skipped = skip.min(ready);
        let mut at = taken + skipped;
        let first = at;
        for frame in out.chunks_exact_mut(2).take((ready - skipped) as usize) {
            let bits = ring.slot(at).load(Ordering::Relaxed);
            frame[0] = f32::from_bits((bits >> 32) as u32);
            frame[1] = f32::from_bits(bits as u32);
            at += 1;
        }
        ring.taken.store(at, Ordering::Release);
        (skipped, (at - first) as usize)
    }
}

/// Where the player leaves the ring of the newest epoch for the output.
#[derive(Default)]
struct SoundSlot {
    epoch: u64,
    ring: Option<SoundReader>,
}

/// What the player thread and the output share.
struct Shared {
    status: StdMutex<PlaybackStatus>,
    /// The epoch being played, 0 while nothing plays. Every restart (open,
    /// seek, replay) is a new epoch with a ring of its own. One number says
    /// both, so the output never plays one epoch's sound on another's clock.
    playing: AtomicU64,
    muted: AtomicBool,
    /// Locked by the player only for the swap; the output only tries.
    sound: StdMutex<SoundSlot>,
    audio_frames_played: AtomicU64,
    audio_frames_skipped: AtomicU64,
}

impl Shared {
    fn new(status: PlaybackStatus) -> Self {
        Self {
            status: StdMutex::new(status),
            playing: AtomicU64::new(0),
            muted: AtomicBool::new(false),
            sound: StdMutex::new(SoundSlot::default()),
            audio_frames_played: AtomicU64::new(0),
            audio_frames_skipped: AtomicU64::new(0),
        }
    }

    /// Starts a new epoch whose sound comes through `ring`; answers it. The
    /// sound buffered before it is never heard again.
    fn start_epoch(&self, ring: SoundReader) -> u64 {
        let mut slot = self.sound.lock().unwrap_or_else(|p| p.into_inner());
        slot.epoch += 1;
        slot.ring = Some(ring);
        slot.epoch
    }

    fn status(&self) -> PlaybackStatus {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        status.audio_frames_played = self.audio_frames_played.load(Ordering::Relaxed);
        status.audio_frames_skipped = self.audio_frames_skipped.load(Ordering::Relaxed);
        status.muted = self.muted.load(Ordering::Relaxed);
        status
    }

    fn update(&self, change: impl FnOnce(&mut PlaybackStatus)) -> PlaybackStatus {
        {
            let mut status = self
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            change(&mut status);
            status.updated_at = now();
        }
        self.status()
    }
}

/// What the output's callback keeps between two calls.
#[derive(Default)]
struct SoundOut {
    epoch: u64,
    ring: Option<SoundReader>,
    /// The epoch `ring` belongs to.
    ring_epoch: u64,
    /// Frames of this epoch played as silence because the sound was not
    /// there: as many are dropped before the sound plays on.
    owed: u64,
}

impl SoundOut {
    /// This epoch's ring, picked up from the player the first time. `None`
    /// when the player holds the slot just now, or already moved on.
    fn current_ring(&mut self, shared: &Shared) -> Option<&mut SoundReader> {
        if self.ring_epoch != self.epoch {
            // Never wait from the real-time thread.
            let mut slot = shared.sound.try_lock().ok()?;
            if slot.epoch != self.epoch {
                return None;
            }
            // The old ring stays in the slot: the player frees it, not the
            // real-time thread.
            std::mem::swap(&mut self.ring, &mut slot.ring);
            self.ring_epoch = self.epoch;
        }
        self.ring.as_mut()
    }
}

/// The output's real-time side: the buffered sound while playing (silence
/// when muted, still pulled), silence while paused. Frame *n* of an epoch's
/// playback is the sound's frame *n* or silence, never an earlier one.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
fn render_into(shared: &Shared, out: &mut SoundOut, buffer: &mut [f32]) {
    let epoch = shared.playing.load(Ordering::Acquire);
    if epoch == 0 {
        buffer.fill(0.0);
        return;
    }
    if out.epoch != epoch {
        out.epoch = epoch;
        out.owed = 0;
    }
    let owed = out.owed;
    let (skipped, played) = out
        .current_ring(shared)
        .map_or((0, 0), |ring| ring.take(owed, buffer));
    let missing = buffer.len() / 2 - played;
    out.owed = owed - skipped + missing as u64;
    if shared.muted.load(Ordering::Relaxed) {
        buffer.fill(0.0);
    } else {
        buffer[played * 2..].fill(0.0);
    }
    shared
        .audio_frames_played
        .fetch_add(played as u64, Ordering::Relaxed);
    shared
        .audio_frames_skipped
        .fetch_add(skipped, Ordering::Relaxed);
}

/// Reads the sound decoder into its ring until the stream ends, a seek
/// starts another, or the player closes.
fn spawn_audio_reader(mut decoder: Decoder, mut ring: SoundWriter, stop: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("videorc-playback-audio".into())
        .spawn(move || read_sound(&mut decoder.stdout, &mut ring, &stop));
}

/// Moves f32 stereo bytes from `source` into `ring` until the source ends or
/// `stop` is set. What does not fit waits here, and a frame split between two
/// reads is put back together.
fn read_sound(source: &mut impl Read, ring: &mut SoundWriter, stop: &AtomicBool) {
    let mut bytes = vec![0_u8; 4096 * AUDIO_FRAME_BYTES];
    // Bytes of a frame whose rest has not arrived, at the front of `bytes`.
    let mut partial = 0;
    while !stop.load(Ordering::Relaxed) {
        let read = match source.read(&mut bytes[partial..]) {
            Ok(0) => return,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let filled = partial + read;
        partial = filled % AUDIO_FRAME_BYTES;
        let whole = filled - partial;
        let mut next = 0;
        loop {
            next += ring.push(&bytes[next..whole]) * AUDIO_FRAME_BYTES;
            if next == whole {
                break;
            }
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(AUDIO_FULL_WAIT);
        }
        bytes.copy_within(whole..filled, 0);
    }
}

// --- the player ---

enum Control {
    Play,
    Pause,
    Seek(u64),
    Close,
    /// macOS only: the FFmpeg player's mute is its shared flag.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Mute(bool),
}

/// A control and, for a request, the signal that it ran.
type Message = (Control, Option<Sender<()>>);

/// How long a control's answer waits for the player thread.
const CONTROL_WAIT: Duration = Duration::from_secs(3);

/// The sound output, where the platform has one for the backend.
#[cfg(any(target_os = "linux", windows))]
type Output = crate::sound_monitor::DeviceOutput;
#[cfg(not(any(target_os = "linux", windows)))]
type Output = ();

#[cfg(any(target_os = "linux", windows))]
fn open_output(shared: &Arc<Shared>) -> Result<Output, String> {
    let shared = shared.clone();
    let mut out = SoundOut::default();
    crate::sound_monitor::DeviceOutput::open_with(move |buffer: &mut [f32]| {
        render_into(&shared, &mut out, buffer)
    })
    .map_err(|error| format!("{error:#}"))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn open_output(_shared: &Arc<Shared>) -> Result<Output, String> {
    Err("This platform plays a recording's sound in the app.".into())
}

struct Thread {
    state: AppState,
    shared: Arc<Shared>,
    control: Receiver<Message>,
    file: PathBuf,
    media: Media,
    size: (u32, u32),
    playback_id: String,
    store: CompositorFrameStore,
    /// The clock: `base_ms` at `started` while playing, `base_ms` while not.
    base_ms: u64,
    /// Where the video decoder started: frame *n* is at
    /// `origin_ms + n / fps`.
    origin_ms: u64,
    started: Option<Instant>,
    video: Option<Decoder>,
    /// Frames read since the last (re)start of the video decoder.
    decoded: u64,
    frame_id: u64,
    audio_stop: Arc<AtomicBool>,
    /// What `Shared::playing` says while this plays (`Shared::start_epoch`).
    epoch: u64,
    output: Option<Output>,
    output_failed: bool,
    last_status: Instant,
}

impl Thread {
    fn frame_len(&self) -> usize {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        w * h + 2 * (w.div_ceil(2) * h.div_ceil(2))
    }

    fn clock_ms(&self) -> u64 {
        let elapsed = self
            .started
            .map_or(0, |started| started.elapsed().as_millis() as u64);
        (self.base_ms + elapsed).min(self.media.duration_ms.max(self.base_ms))
    }

    fn frame_time_ms(&self, index: u64) -> u64 {
        self.origin_ms + ((index as f64) * 1000.0 / self.media.fps).round() as u64
    }

    fn emit(&self, status: &PlaybackStatus) {
        self.state.emit_event(PLAYBACK_STATUS_EVENT, status);
    }

    fn set_state(&mut self, next: PlaybackState, message: Option<String>) {
        let position_ms = self.clock_ms();
        let status = self.shared.update(|status| {
            status.state = next;
            status.position_ms = position_ms;
            if message.is_some() {
                status.message = message;
            }
        });
        self.emit(&status);
        self.last_status = Instant::now();
    }

    /// Both decoders from `position_ms`; the buffered sound is dropped.
    fn restart(&mut self, position_ms: u64) -> Result<(), String> {
        self.video = None;
        self.audio_stop.store(true, Ordering::Relaxed);
        self.audio_stop = Arc::new(AtomicBool::new(false));
        self.base_ms = position_ms;
        self.origin_ms = position_ms;
        self.decoded = 0;
        self.video = Some(video_decoder(
            &self.file,
            position_ms,
            self.size,
            self.media.fps,
        )?);
        let (writer, reader) = sound_ring(AUDIO_BUFFER_FRAMES);
        self.epoch = self.shared.start_epoch(reader);
        if self.media.has_audio {
            match audio_decoder(&self.file, position_ms) {
                Ok(decoder) => spawn_audio_reader(decoder, writer, self.audio_stop.clone()),
                Err(error) => eprintln!("[playback] the sound did not start: {error}"),
            }
        }
        Ok(())
    }

    /// The next frame from the decoder, or `None` at its end.
    fn read_frame(&mut self) -> Option<(Vec<u8>, u64)> {
        let len = self.frame_len();
        let decoder = self.video.as_mut()?;
        let Some(bytes) = read_video_pixels(&mut decoder.stdout, &self.store, len) else {
            self.video = None;
            return None;
        };
        let at = self.frame_time_ms(self.decoded);
        self.decoded += 1;
        Some((bytes, at))
    }

    fn publish(&mut self, bytes: Vec<u8>, position_ms: u64) {
        self.frame_id += 1;
        self.store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .publish_with_metadata(
                self.frame_id,
                self.size.0,
                self.size.1,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                Default::default(),
                Instant::now(),
                bytes,
            );
        crate::playback_cpu_ring::notify_frame(&self.state);
        let frames = self.frame_id;
        self.shared.update(|status| {
            status.frames_published = frames;
        });
        self.state.emit_event(
            PLAYBACK_FRAME_READY_EVENT,
            PlaybackFrameReady {
                playback_id: self.playback_id.clone(),
                frame_id: self.frame_id,
                width: self.size.0,
                height: self.size.1,
                position_ms,
                iosurface_id: None,
                updated_at: now(),
            },
        );
    }

    /// The frame at the clock now, shown at once (open, a paused seek).
    fn show_first_frame(&mut self) -> bool {
        match self.read_frame() {
            Some((bytes, at)) => {
                self.publish(bytes, at);
                true
            }
            None => false,
        }
    }

    fn play(&mut self) {
        let state = self.shared.status().state;
        if state == PlaybackState::Playing {
            return;
        }
        if state == PlaybackState::Ended || self.video.is_none() {
            // `play` after the end starts over from the top.
            let from = if state == PlaybackState::Ended {
                0
            } else {
                self.base_ms
            };
            if let Err(error) = self.restart(from) {
                self.fail(error);
                return;
            }
            // As a seek does: the first picture is up, and the sound decoder
            // has had as long to start, before the clock runs.
            self.show_first_frame();
        }
        if self.media.has_audio && self.output.is_none() && !self.output_failed {
            match open_output(&self.shared) {
                Ok(output) => self.output = Some(output),
                Err(error) => {
                    // The picture plays on; the status says why there is no sound.
                    self.output_failed = true;
                    self.shared.update(|status| {
                        status.message = Some(format!("The sound did not start: {error}"));
                    });
                }
            }
        }
        self.started = Some(Instant::now());
        self.shared.playing.store(self.epoch, Ordering::Release);
        self.set_state(PlaybackState::Playing, None);
    }

    fn pause(&mut self) {
        if self.shared.status().state != PlaybackState::Playing {
            return;
        }
        self.base_ms = self.clock_ms();
        self.started = None;
        self.shared.playing.store(0, Ordering::Release);
        // The decoders keep their place: they wait behind a full pipe.
        self.set_state(PlaybackState::Paused, None);
    }

    fn seek(&mut self, position_ms: u64) {
        let position_ms = position_ms.min(self.media.duration_ms);
        let playing = self.shared.status().state == PlaybackState::Playing;
        self.shared.playing.store(0, Ordering::Release);
        self.started = None;
        if let Err(error) = self.restart(position_ms) {
            self.fail(error);
            return;
        }
        self.show_first_frame();
        if playing {
            self.started = Some(Instant::now());
            self.shared.playing.store(self.epoch, Ordering::Release);
            self.set_state(PlaybackState::Playing, None);
        } else {
            self.set_state(PlaybackState::Paused, None);
        }
    }

    fn fail(&mut self, message: String) {
        self.video = None;
        self.shared.playing.store(0, Ordering::Release);
        self.started = None;
        self.set_state(PlaybackState::Failed, Some(message));
    }

    fn end(&mut self) {
        self.base_ms = self.media.duration_ms;
        self.started = None;
        self.shared.playing.store(0, Ordering::Release);
        self.set_state(PlaybackState::Ended, None);
    }

    fn run(mut self) {
        loop {
            let playing = self.started.is_some();
            let wait = if playing {
                Duration::from_millis(2)
            } else {
                STATUS_TICK
            };
            match self.control.recv_timeout(wait) {
                Ok((control, ack)) => {
                    let close = matches!(control, Control::Close);
                    match control {
                        Control::Play => self.play(),
                        Control::Pause => self.pause(),
                        Control::Seek(position) => self.seek(position),
                        Control::Close | Control::Mute(_) => {}
                    }
                    if let Some(ack) = ack {
                        let _ = ack.send(());
                    }
                    if close {
                        break;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.started.is_none() {
                continue;
            }
            // Publish every frame the clock has reached; drop the ones it is
            // well past (a slow decode), keep the newest.
            let clock = self.clock_ms();
            let frame_ms = (1000.0 / self.media.fps).max(1.0) as u64;
            loop {
                let next_at = self.frame_time_ms(self.decoded);
                if next_at > clock {
                    break;
                }
                match self.read_frame() {
                    Some((bytes, at)) => {
                        if at + 2 * frame_ms >= clock || self.frame_time_ms(self.decoded) > clock {
                            self.publish(bytes, at);
                        }
                    }
                    None => {
                        self.end();
                        break;
                    }
                }
            }
            if self.started.is_some()
                && self.clock_ms() >= self.media.duration_ms
                && self.media.duration_ms > 0
            {
                self.end();
            }
            if self.started.is_some() && self.last_status.elapsed() >= STATUS_TICK {
                let position_ms = self.clock_ms();
                let status = self
                    .shared
                    .update(|status| status.position_ms = position_ms);
                self.emit(&status);
                self.last_status = Instant::now();
            }
        }
        self.audio_stop.store(true, Ordering::Relaxed);
        self.shared.playing.store(0, Ordering::Release);
        self.video = None;
        self.output = None;
    }
}

struct Player {
    playback_id: String,
    shared: Arc<Shared>,
    control: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.control.send((Control::Close, None));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The one playback (on `AppState`).
#[derive(Default)]
pub struct PlaybackService {
    player: StdMutex<Option<Player>>,
    /// macOS: AVFoundation's player (`playback_avf.rs`).
    #[cfg(target_os = "macos")]
    mac: StdMutex<Option<crate::playback_avf::MacPlayer>>,
    next_id: AtomicU64,
    /// The last status after a close or a refusal, for `playback.status`.
    last: StdMutex<Option<PlaybackStatus>>,
}

impl std::fmt::Debug for PlaybackService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlaybackService")
            .finish_non_exhaustive()
    }
}

fn surface() -> PlaybackSurface {
    if cfg!(target_os = "macos") {
        PlaybackSurface::Iosurface
    } else {
        PlaybackSurface::CpuRing
    }
}

impl PlaybackService {
    fn take(&self) -> Option<Player> {
        self.player.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    fn remember(&self, status: PlaybackStatus) -> PlaybackStatus {
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(status.clone());
        status
    }

    pub fn status(&self) -> PlaybackStatus {
        #[cfg(target_os = "macos")]
        if let Some(player) = self.mac.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            return player.status();
        }
        if let Some(player) = self
            .player
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            return player.shared.status();
        }
        self.last
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .unwrap_or_else(|| PlaybackStatus::closed(now()))
    }

    /// Sends a control and the receiver of its signal, when a playback is
    /// open.
    fn send(&self, control: Control) -> Option<Receiver<()>> {
        let guard = self.player.lock().unwrap_or_else(|p| p.into_inner());
        let player = guard.as_ref()?;
        let (ack_tx, ack_rx) = mpsc::channel();
        player.control.send((control, Some(ack_tx))).ok()?;
        Some(ack_rx)
    }
}

/// `playback.close`: nothing open after it.
pub async fn close(state: &AppState) -> PlaybackStatus {
    let player = state.playback.take();
    if let Some(player) = player {
        // Joining waits for FFmpeg to be reaped: off the async runtime.
        let _ = tokio::task::spawn_blocking(move || drop(player)).await;
        #[cfg(target_os = "linux")]
        crate::linux_memory::give_back_soon(state);
    }
    #[cfg(target_os = "macos")]
    {
        let mac = state
            .playback
            .mac
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(mut mac) = mac {
            // AVFoundation's objects go on the main run loop.
            let _ = tokio::task::spawn_blocking(move || mac.close()).await;
        }
    }
    state.playback_frames.install(None);
    let status = state.playback.remember(PlaybackStatus::closed(now()));
    state.emit_event(PLAYBACK_STATUS_EVENT, &status);
    status
}

fn refused(
    state: &AppState,
    session_id: &str,
    refusal: Option<PlaybackRefusal>,
    message: String,
) -> PlaybackStatus {
    let status = state.playback.remember(PlaybackStatus {
        state: PlaybackState::Failed,
        session_id: Some(session_id.to_string()),
        refusal,
        message: Some(message),
        ..PlaybackStatus::closed(now())
    });
    state.emit_event(PLAYBACK_STATUS_EVENT, &status);
    status
}

/// `playback.open`: closes any playback, checks the file, probes it, and
/// answers once the first frame is in the ring (paused at 0:00).
// macOS returns from its cfg block early; elsewhere FFmpeg is the tail.
#[cfg_attr(target_os = "macos", allow(clippy::needless_return))]
pub async fn open(state: &AppState, params: PlaybackOpenParams) -> PlaybackStatus {
    close(state).await;
    let session_id = params.session_id.clone();
    let path = match crate::session_recording_path(state, &session_id) {
        Ok(path) => PathBuf::from(path),
        Err(_) => {
            return refused(
                state,
                &session_id,
                Some(PlaybackRefusal::NotFound),
                "This recording's file is gone.".into(),
            );
        }
    };
    let checked = tokio::task::spawn_blocking(move || {
        let file = inspect_file(&path).map_err(|refusal| (Some(refusal), String::new()))?;
        let media = probe(&file).map_err(|message| (None, message))?;
        Ok::<_, (Option<PlaybackRefusal>, String)>((file, media))
    })
    .await;
    let (file, media) = match checked {
        Ok(Ok(found)) => found,
        Ok(Err((refusal, message))) => {
            let message = match refusal {
                Some(PlaybackRefusal::NotFound) => "This recording's file is gone.".into(),
                Some(PlaybackRefusal::NotMp4) => "Only MP4 recordings play in Videorc.".into(),
                Some(PlaybackRefusal::NotReady) => {
                    "This recording is still being saved. Try again in a moment.".into()
                }
                None => message,
            };
            return refused(state, &session_id, refusal, message);
        }
        Err(error) => return refused(state, &session_id, None, error.to_string()),
    };

    let max = (
        params
            .max_width
            .filter(|w| *w >= 2)
            .unwrap_or(DEFAULT_MAX.0),
        params
            .max_height
            .filter(|h| *h >= 2)
            .unwrap_or(DEFAULT_MAX.1),
    );
    let size = fit_size(media.width, media.height, max);
    let id = state.playback.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let playback_id = format!("playback-{id}");
    // macOS: AVFoundation plays it (sound, clock, IOSurface frames).
    #[cfg(target_os = "macos")]
    {
        let base = PlaybackStatus {
            state: PlaybackState::Opening,
            playback_id: Some(playback_id.clone()),
            session_id: Some(session_id.clone()),
            duration_ms: media.duration_ms,
            width: size.0,
            height: size.1,
            fps: media.fps,
            has_audio: media.has_audio,
            surface: surface(),
            ..PlaybackStatus::closed(now())
        };
        let owned = state.clone();
        let opened = tokio::task::spawn_blocking(move || {
            crate::playback_avf::MacPlayer::open(owned, &file, base, size)
        })
        .await;
        return match opened {
            Ok(Ok(player)) => {
                let status = player.status();
                *state.playback.mac.lock().unwrap_or_else(|p| p.into_inner()) = Some(player);
                state.emit_event(PLAYBACK_STATUS_EVENT, &status);
                status
            }
            Ok(Err(message)) => refused(state, &session_id, None, message),
            Err(error) => refused(state, &session_id, None, error.to_string()),
        };
    }
    #[cfg(not(target_os = "macos"))]
    open_ffmpeg(state, session_id, playback_id, file, media, size).await
}

/// Windows and Linux: FFmpeg decodes into the playback ring and the sound
/// plays on the platform output.
#[cfg_attr(target_os = "macos", allow(dead_code))]
async fn open_ffmpeg(
    state: &AppState,
    session_id: String,
    playback_id: String,
    file: PathBuf,
    media: Media,
    size: (u32, u32),
) -> PlaybackStatus {
    let shared = Arc::new(Shared::new(PlaybackStatus {
        state: PlaybackState::Opening,
        playback_id: Some(playback_id.clone()),
        session_id: Some(session_id.clone()),
        duration_ms: media.duration_ms,
        width: size.0,
        height: size.1,
        fps: media.fps,
        has_audio: media.has_audio,
        surface: surface(),
        ..PlaybackStatus::closed(now())
    }));
    let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
    if surface() == PlaybackSurface::CpuRing {
        state.playback_frames.install(Some(store.clone()));
    }
    let (control_tx, control_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let mut thread = Thread {
        state: state.clone(),
        shared: shared.clone(),
        control: control_rx,
        file,
        media,
        size,
        playback_id: playback_id.clone(),
        store,
        base_ms: 0,
        origin_ms: 0,
        started: None,
        video: None,
        decoded: 0,
        frame_id: 0,
        audio_stop: Arc::new(AtomicBool::new(false)),
        epoch: 0,
        output: None,
        output_failed: false,
        last_status: Instant::now(),
    };
    let spawned = std::thread::Builder::new()
        .name("videorc-playback".into())
        .spawn(move || {
            let first = thread.restart(0).and_then(|()| {
                if thread.show_first_frame() {
                    Ok(())
                } else {
                    Err("The recording's first frame could not be decoded.".to_string())
                }
            });
            let ok = first.is_ok();
            let _ = ready_tx.send(first);
            if ok {
                thread.run();
            } else {
                // `run` never gets to stop the sound reader this open started.
                thread.audio_stop.store(true, Ordering::Relaxed);
            }
        });
    let handle = match spawned {
        Ok(handle) => handle,
        Err(error) => {
            state.playback_frames.install(None);
            return refused(
                state,
                &session_id,
                None,
                format!("Playback did not start: {error}"),
            );
        }
    };
    let ready = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(FIRST_FRAME_WAIT)).await;
    match ready {
        Ok(Ok(Ok(()))) => {}
        other => {
            let message = match other {
                Ok(Ok(Err(message))) => message,
                _ => "The recording's first frame took too long to decode.".to_string(),
            };
            let _ = control_tx.send((Control::Close, None));
            let _ = tokio::task::spawn_blocking(move || handle.join()).await;
            state.playback_frames.install(None);
            return refused(state, &session_id, None, message);
        }
    }
    let status = shared.update(|status| status.state = PlaybackState::Paused);
    *state
        .playback
        .player
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(Player {
        playback_id,
        shared,
        control: control_tx,
        thread: Some(handle),
    });
    state.emit_event(PLAYBACK_STATUS_EVENT, &status);
    status
}

/// macOS: the control on AVFoundation's player, off the async runtime (it
/// waits for the main run loop). `None` when no macOS playback is open.
#[cfg(target_os = "macos")]
async fn mac_control(state: &AppState, control: Control) -> Option<PlaybackStatus> {
    let service = state.playback.clone();
    let status = tokio::task::spawn_blocking(move || {
        let guard = service.mac.lock().unwrap_or_else(|p| p.into_inner());
        let player = guard.as_ref()?;
        Some(match control {
            Control::Play => player.play(),
            Control::Pause => player.pause(),
            Control::Seek(position) => player.seek(position),
            Control::Mute(muted) => player.mute(muted),
            Control::Close => player.status(),
        })
    })
    .await
    .ok()
    .flatten()?;
    state.emit_event(PLAYBACK_STATUS_EVENT, &status);
    Some(status)
}

/// A control, answered with the status once the player thread ran it (a
/// seek's first frame is in the ring by then).
async fn control(state: &AppState, control: Control) -> PlaybackStatus {
    #[cfg(target_os = "macos")]
    let control = {
        let mac = match &control {
            Control::Play => Some(Control::Play),
            Control::Pause => Some(Control::Pause),
            Control::Seek(position) => Some(Control::Seek(*position)),
            _ => None,
        };
        if let Some(mac) = mac
            && let Some(status) = mac_control(state, mac).await
        {
            return status;
        }
        control
    };
    if let Some(ack) = state.playback.send(control) {
        let _ = tokio::task::spawn_blocking(move || ack.recv_timeout(CONTROL_WAIT)).await;
    }
    state.playback.status()
}

pub async fn play(state: &AppState) -> PlaybackStatus {
    control(state, Control::Play).await
}

pub async fn pause(state: &AppState) -> PlaybackStatus {
    control(state, Control::Pause).await
}

pub async fn seek(state: &AppState, position_ms: u64) -> PlaybackStatus {
    control(state, Control::Seek(position_ms)).await
}

/// `playback.mute`: the sound goes silent and keeps its place.
pub async fn mute(state: &AppState, muted: bool) -> PlaybackStatus {
    #[cfg(target_os = "macos")]
    if let Some(status) = mac_control(state, Control::Mute(muted)).await {
        return status;
    }
    let guard = state
        .playback
        .player
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(player) = guard.as_ref() {
        player.shared.muted.store(muted, Ordering::Relaxed);
        let status = player.shared.update(|_| {});
        drop(guard);
        state.emit_event(PLAYBACK_STATUS_EVENT, &status);
        return status;
    }
    drop(guard);
    state.playback.status()
}

/// The open playback's id, for a frame event's reader.
#[allow(dead_code)]
pub fn playback_id(state: &AppState) -> Option<String> {
    state
        .playback
        .player
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|player| player.playback_id.clone())
}

/// A leased frame on its socket: the lease id and the frame, whose
/// IOSurface stays valid until the release or the socket's end.
#[cfg(target_os = "macos")]
pub(crate) type PlaybackFrameLease = Option<(String, Arc<crate::playback_avf::Frame>)>;
#[cfg(not(target_os = "macos"))]
pub(crate) type PlaybackFrameLease = Option<(String, ())>;

/// `playback.frame.acquire` and `playback.frame.release` on the socket's
/// own task (like the preview's frame leases): `None` for every other
/// message. Main-process (admin) credential only; one lease at a time; the
/// lease ends with the socket. macOS only: elsewhere the frames are in the
/// playback ring (`playback.cpu.*`).
pub(crate) fn handle_playback_frame_lease_control(
    state: &AppState,
    role: crate::backend_authority::BackendRole,
    lease: &mut PlaybackFrameLease,
    text: &str,
) -> Option<crate::protocol::ServerResponse> {
    use crate::protocol::{ClientCommand, ServerResponse};
    use videorc_protocol::playback::{PlaybackFrameAcquireParams, PlaybackFrameReleaseParams};

    if !text.contains("playback.frame.") {
        return None;
    }
    let command = serde_json::from_str::<ClientCommand>(text).ok()?;
    let acquire = match command.method.as_str() {
        "playback.frame.acquire" => true,
        "playback.frame.release" => false,
        _ => return None,
    };
    if role != crate::backend_authority::BackendRole::Admin {
        return Some(ServerResponse::error(
            command.id,
            "forbidden",
            "Playback frame leases require the main-process credential.",
        ));
    }
    if !acquire {
        return Some(
            match serde_json::from_value::<PlaybackFrameReleaseParams>(command.params) {
                Ok(params) => {
                    let matches = lease.as_ref().is_some_and(|(id, _)| *id == params.lease_id);
                    if matches {
                        *lease = None;
                    }
                    ServerResponse::ok(command.id, matches)
                }
                Err(error) => {
                    ServerResponse::error(command.id, "invalid-params", error.to_string())
                }
            },
        );
    }
    let params = match serde_json::from_value::<PlaybackFrameAcquireParams>(command.params) {
        Ok(params) => params,
        Err(error) => {
            return Some(ServerResponse::error(
                command.id,
                "invalid-params",
                error.to_string(),
            ));
        }
    };
    if lease.is_some() {
        return Some(ServerResponse::error(
            command.id,
            "playback-frame-busy",
            "Release the outstanding playback frame first.",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let frame = state
            .playback
            .mac
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|player| player.playback_id == params.playback_id)
            .and_then(|player| player.latest());
        Some(match frame {
            Some(frame) => {
                let response = ServerResponse::ok(command.id, &frame.frame);
                *lease = Some((params.lease_id, frame));
                response
            }
            None => ServerResponse::ok(command.id, serde_json::Value::Null),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, params);
        Some(ServerResponse::error(
            command.id,
            "playback-frame-unsupported",
            "Playback frames come through the playback ring here (playback.cpu.open).",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_reuses_complete_frames_without_overwriting_a_reader() {
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        // 4x2 I420, including both chroma planes.
        let publish = |sequence: u64| {
            let pixels = [sequence as u8; 12];
            let bytes = read_video_pixels(&mut &pixels[..], &store, pixels.len()).unwrap();
            assert_eq!(bytes, pixels);
            store.lock().unwrap().publish_with_metadata(
                sequence,
                4,
                2,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                Default::default(),
                Instant::now(),
                bytes,
            )
        };
        for sequence in 1..=300 {
            publish(sequence);
        }
        assert_eq!(store.lock().unwrap().stats().buffer_allocations, 2);
        let held = publish(301);
        for sequence in 302..=306 {
            publish(sequence);
        }
        assert_eq!(held.bytes, [held.sequence as u8; 12]);
        assert_eq!(store.lock().unwrap().stats().buffer_allocations, 3);
        drop(held);
        // A truncated last frame must not publish old chroma from the spare.
        assert!(read_video_pixels(&mut &[0; 9][..], &store, 12).is_none());
        assert!(read_video_pixels(&mut &[][..], &store, 12).is_none());
        assert_eq!(store.lock().unwrap().latest().unwrap().sequence, 306);
        publish(307);
    }

    fn boxes(spec: &[(u32, &[u8; 4])], tail: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (size, kind) in spec {
            bytes.extend_from_slice(&size.to_be_bytes());
            bytes.extend_from_slice(*kind);
            bytes.resize(bytes.len() + (*size as usize).saturating_sub(8), 0);
        }
        bytes.resize(bytes.len() + tail, 0);
        bytes
    }

    fn walk(bytes: &[u8]) -> Option<Vec<String>> {
        mp4_top_level_box_types(
            |offset, length| {
                let start = (offset as usize).min(bytes.len());
                let end = (start + length).min(bytes.len());
                Ok(bytes[start..end].to_vec())
            },
            bytes.len() as u64,
        )
    }

    #[test]
    fn a_finished_mp4_has_its_moov() {
        let file = boxes(&[(24, b"ftyp"), (16, b"mdat"), (32, b"moov")], 0);
        assert_eq!(walk(&file).unwrap(), ["ftyp", "mdat", "moov"]);
    }

    #[test]
    fn a_recording_in_progress_has_an_open_mdat_and_no_moov() {
        let mut file = boxes(&[(24, b"ftyp")], 0);
        file.extend_from_slice(&0_u32.to_be_bytes());
        file.extend_from_slice(b"mdat");
        file.resize(file.len() + 100, 0);
        let types = walk(&file).unwrap();
        assert_eq!(types, ["ftyp", "mdat"]);
        assert!(!types.iter().any(|kind| kind == "moov"));
    }

    #[test]
    fn bytes_that_are_not_boxes_are_refused() {
        assert!(walk(&[0, 0, 0, 4, b'f', b't', b'y', b'p']).is_none());
        assert!(walk(&[0, 0, 0, 16, 0x01, 0x02, 0x03, 0x04, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn the_decode_fits_the_slot_and_is_never_enlarged() {
        assert_eq!(fit_size(3840, 2160, (1920, 1080)), (1920, 1080));
        assert_eq!(fit_size(1280, 720, (1920, 1080)), (1280, 720));
        assert_eq!(fit_size(1080, 1920, (1920, 1080)), (608, 1080));
        assert_eq!(fit_size(1921, 1081, (1920, 1080)).0 % 2, 0);
    }

    #[test]
    fn refusals_are_typed() {
        assert_eq!(
            inspect_file(Path::new("relative.mp4")),
            Err(PlaybackRefusal::NotFound)
        );
        let dir = std::env::temp_dir().join(format!("videorc-playback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mkv = dir.join("take.mkv");
        std::fs::write(&mkv, b"x").unwrap();
        assert_eq!(inspect_file(&mkv), Err(PlaybackRefusal::NotMp4));
        let empty = dir.join("empty.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(inspect_file(&empty), Err(PlaybackRefusal::NotReady));
        let open = dir.join("open.mp4");
        std::fs::write(&open, boxes(&[(24, b"ftyp"), (16, b"mdat")], 0)).unwrap();
        assert_eq!(inspect_file(&open), Err(PlaybackRefusal::NotReady));
        let done = dir.join("done.mp4");
        std::fs::write(
            &done,
            boxes(&[(24, b"ftyp"), (16, b"mdat"), (16, b"moov")], 0),
        )
        .unwrap();
        assert!(inspect_file(&done).is_ok());
        assert_eq!(
            inspect_file(&dir.join("missing.mp4")),
            Err(PlaybackRefusal::NotFound)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How long a test waits for a reader thread before it fails.
    const TEST_WAIT: Duration = Duration::from_secs(30);

    /// Stream frames `range` as the decoder writes them: frame *n* is
    /// (n + 1, -(n + 1)), so a frame names its place and silence is no frame.
    fn sound_bytes(range: std::ops::Range<usize>) -> Vec<u8> {
        range
            .flat_map(|n| [(n + 1) as f32, -((n + 1) as f32)])
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    /// An output on a playback that plays epoch after epoch. It holds what
    /// `render_into` promises for every frame it renders.
    struct Listener {
        shared: Shared,
        out: SoundOut,
        /// Frames rendered since the epoch started, while it played.
        rendered: usize,
    }

    impl Listener {
        fn new() -> Self {
            Self {
                shared: Shared::new(PlaybackStatus::closed(now())),
                out: SoundOut::default(),
                rendered: 0,
            }
        }

        /// A restart, as the player does it: stop, swap the ring, play.
        fn restart(&mut self, capacity: usize) -> SoundWriter {
            self.shared.playing.store(0, Ordering::Release);
            let (writer, reader) = sound_ring(capacity);
            let epoch = self.shared.start_epoch(reader);
            self.shared.playing.store(epoch, Ordering::Release);
            self.rendered = 0;
            writer
        }

        /// Renders `frames` and answers which of them were heard, after
        /// checking that each is silence or the stream's frame at its place.
        fn render(&mut self, frames: usize) -> Vec<bool> {
            // Not silence, so a frame left unwritten shows.
            let mut buffer = vec![0.25_f32; frames * 2];
            render_into(&self.shared, &mut self.out, &mut buffer);
            let heard = buffer
                .chunks_exact(2)
                .enumerate()
                .map(|(index, frame)| {
                    if frame == [0.0, 0.0] {
                        return false;
                    }
                    let place = (self.rendered + index + 1) as f32;
                    assert_eq!(frame, [place, -place], "a frame off its place");
                    true
                })
                .collect();
            self.rendered += frames;
            heard
        }

        /// The status's played and skipped frames.
        fn counted(&self) -> (u64, u64) {
            let status = self.shared.status();
            (status.audio_frames_played, status.audio_frames_skipped)
        }
    }

    #[test]
    fn the_sound_ring_is_empty_then_full_then_wraps() {
        let (mut writer, mut reader) = sound_ring(4);
        let mut out = [9.0_f32; 8];
        assert_eq!(reader.take(0, &mut out), (0, 0));
        assert_eq!(reader.take(3, &mut out), (0, 0), "nothing to skip");
        assert_eq!(out, [9.0; 8]);
        assert_eq!(writer.push(&sound_bytes(0..6)), 4, "only what fits");
        assert_eq!(writer.push(&sound_bytes(4..6)), 0, "full");
        assert_eq!(reader.take(1, &mut out[..4]), (1, 2));
        assert_eq!(out[..4], [2.0, -2.0, 3.0, -3.0]);
        assert_eq!(writer.push(&sound_bytes(4..9)), 3, "over the end");
        assert_eq!(reader.take(0, &mut out), (0, 4));
        assert_eq!(out, [4.0, -4.0, 5.0, -5.0, 6.0, -6.0, 7.0, -7.0]);
        assert_eq!(reader.take(0, &mut out), (0, 0));
        for n in 7..100 {
            assert_eq!(writer.push(&sound_bytes(n..n + 1)), 1);
            assert_eq!(reader.take(0, &mut out[..2]), (0, 1));
            assert_eq!(out[0], (n + 1) as f32);
        }
        // Asked to skip more than there is: all of it goes, none is taken.
        assert_eq!(writer.push(&sound_bytes(0..3)), 3);
        assert_eq!(reader.take(5, &mut out), (3, 0));
    }

    #[test]
    fn sound_that_came_late_is_skipped_not_played_late() {
        let mut listener = Listener::new();
        let mut writer = listener.restart(1000);
        assert_eq!(listener.render(100), [false; 100]);
        assert_eq!(listener.counted(), (0, 0), "silence is not played sound");
        // Less than is owed: all of it is skipped and the rest stays owed.
        writer.push(&sound_bytes(0..30));
        assert_eq!(listener.render(50), [false; 50]);
        assert_eq!(listener.counted(), (0, 30));
        writer.push(&sound_bytes(30..400));
        assert_eq!(listener.render(100), [true; 100]);
        assert_eq!(listener.counted(), (100, 150));
        assert_eq!(listener.render(100), [true; 100]);
        assert_eq!(listener.counted(), (200, 150));
    }

    #[test]
    fn a_partly_filled_buffer_ends_in_silence_and_owes_just_that() {
        let mut listener = Listener::new();
        let mut writer = listener.restart(1000);
        writer.push(&sound_bytes(0..7));
        let heard = listener.render(10);
        assert_eq!(heard, [[true; 7].as_slice(), &[false; 3]].concat());
        assert_eq!(listener.counted(), (7, 0));
        writer.push(&sound_bytes(7..40));
        assert_eq!(listener.render(10), [true; 10]);
        assert_eq!(listener.counted(), (17, 3));
    }

    #[test]
    fn a_ring_the_player_holds_costs_silence_that_is_skipped() {
        let mut listener = Listener::new();
        let mut writer = listener.restart(1000);
        writer.push(&sound_bytes(0..100));
        let (mut out, mut buffer) = (SoundOut::default(), [1.0_f32; 20]);
        {
            let _held = listener.shared.sound.lock().unwrap();
            render_into(&listener.shared, &mut out, &mut buffer);
        }
        assert_eq!(buffer, [0.0; 20]);
        assert_eq!(listener.counted(), (0, 0));
        listener.out = out;
        listener.rendered = 10;
        assert_eq!(listener.render(10), [true; 10]);
        assert_eq!(listener.counted(), (10, 10));
    }

    #[test]
    fn a_restart_drops_the_old_sound_and_what_it_owed() {
        let mut listener = Listener::new();
        let mut old = listener.restart(1000);
        listener.render(300);
        // Buffered before the seek: none of it may be heard after it.
        old.push(&sound_bytes(500..600));
        let mut new = listener.restart(1000);
        // The old reader's last read lands after the seek.
        old.push(&sound_bytes(600..700));
        assert_eq!(listener.render(10), [false; 10]);
        new.push(&sound_bytes(0..100));
        old.push(&sound_bytes(700..800));
        assert_eq!(listener.render(20), [true; 20]);
        assert_eq!(listener.counted(), (20, 10), "300 were owed before it");
    }

    #[test]
    fn an_output_late_for_a_seek_leaves_the_new_sound_alone() {
        let mut listener = Listener::new();
        listener.restart(1000);
        let late = listener.shared.playing.load(Ordering::Acquire);
        let mut new = listener.restart(1000);
        new.push(&sound_bytes(0..100));
        listener.out.epoch = late;
        assert!(listener.out.current_ring(&listener.shared).is_none());
        assert_eq!(listener.render(10), [true; 10]);
        assert_eq!(listener.counted(), (10, 0));
    }

    /// A sound decoder that writes `frames` frames in reads of `chunk` bytes
    /// and says when each read begins: all before it is in the ring by then.
    struct FakeSound {
        bytes: std::io::Cursor<Vec<u8>>,
        chunk: usize,
        reads: Sender<()>,
    }

    impl FakeSound {
        fn new(frames: usize, chunk: usize) -> (Self, Receiver<()>) {
            let (reads, asked) = mpsc::channel();
            let bytes = std::io::Cursor::new(sound_bytes(0..frames));
            let sound = Self {
                bytes,
                chunk,
                reads,
            };
            (sound, asked)
        }
    }

    impl Read for FakeSound {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.reads.send(());
            let len = buffer.len().min(self.chunk);
            self.bytes.read(&mut buffer[..len])
        }
    }

    #[test]
    fn the_reader_and_the_output_together_keep_every_frame_in_its_place() {
        const FRAMES: usize = 200_000;
        // Not a whole number of frames, so reads split them.
        const CHUNK: usize = 8 * 1000 + 3;
        let mut listener = Listener::new();
        let mut writer = listener.restart(4000);
        let (mut sound, asked) = FakeSound::new(FRAMES, CHUNK);
        let reader = std::thread::spawn(move || {
            read_sound(&mut sound, &mut writer, &AtomicBool::new(false));
        });
        asked.recv().unwrap();
        // Render what each finished read brought while the reader goes on, and
        // now and then more than there is, so silence is owed mid-stream.
        let mut first = true;
        for (read, ()) in asked.iter().enumerate() {
            let heard = listener.render(1001);
            if std::mem::take(&mut first) {
                assert_eq!(heard[..1000], [true; 1000]);
            }
            if read % 16 == 15 {
                listener.render(480);
            }
        }
        reader.join().unwrap();
        // Whatever is left, and then some: every frame was heard or skipped,
        // once.
        for _ in 0..FRAMES / 480 + 2 {
            listener.render(480);
        }
        let (played, skipped) = listener.counted();
        assert_eq!(played + skipped, FRAMES as u64);
        assert!(played >= 1000);
    }

    #[test]
    fn the_reader_keeps_what_a_full_ring_has_no_room_for() {
        const FRAMES: usize = 1000;
        let mut listener = Listener::new();
        let mut writer = listener.restart(100);
        // All of it in one read, ten times what the ring holds.
        let (mut sound, _asked) = FakeSound::new(FRAMES, usize::MAX);
        let reader = std::thread::spawn(move || {
            read_sound(&mut sound, &mut writer, &AtomicBool::new(false));
        });
        let deadline = Instant::now() + TEST_WAIT;
        while listener.counted().0 + listener.counted().1 < FRAMES as u64 {
            assert!(Instant::now() < deadline, "the reader lost a frame");
            listener.render(10);
            std::thread::yield_now();
        }
        reader.join().unwrap();
        listener.render(10);
        let (played, skipped) = listener.counted();
        assert_eq!(played + skipped, FRAMES as u64);
    }

    #[test]
    fn a_stopped_reader_leaves_a_full_ring() {
        let (mut writer, _reader) = sound_ring(10);
        let (mut sound, asked) = FakeSound::new(1000, usize::MAX);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (done, ended) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            read_sound(&mut sound, &mut writer, &stopped);
            let _ = done.send(());
        });
        asked.recv().unwrap();
        stop.store(true, Ordering::Relaxed);
        ended
            .recv_timeout(TEST_WAIT)
            .expect("the stop did not end a reader waiting on a full ring");
        reader.join().unwrap();
        assert!(asked.recv().is_err(), "it read on after the stop");
    }

    #[test]
    fn muted_playback_still_pulls_the_sound_and_paused_does_not() {
        let mut listener = Listener::new();
        let mut writer = listener.restart(1000);
        writer.push(&sound_bytes(0..100));
        listener.shared.muted.store(true, Ordering::Relaxed);
        assert_eq!(listener.render(10), [false; 10]);
        assert_eq!(listener.counted(), (10, 0));
        listener.shared.muted.store(false, Ordering::Relaxed);
        assert_eq!(listener.render(10), [true; 10]);
        // Owe five, then pause: the pause neither takes nor owes.
        assert_eq!(
            listener.render(85),
            [[true; 80].as_slice(), &[false; 5]].concat()
        );
        writer.push(&sound_bytes(100..200));
        let epoch = listener.shared.playing.swap(0, Ordering::AcqRel);
        let place = listener.rendered;
        assert_eq!(listener.render(50), [false; 50]);
        assert_eq!(listener.counted(), (100, 0));
        listener.rendered = place;
        listener.shared.playing.store(epoch, Ordering::Release);
        assert_eq!(listener.render(10), [true; 10]);
        assert_eq!(listener.counted(), (110, 5));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closing_a_player_asks_for_its_memory_back() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        close(&state).await;
        assert_eq!(crate::linux_memory::requests(&state), 0, "nothing was open");

        let (control, _messages) = mpsc::channel();
        *state.playback.player.lock().unwrap() = Some(Player {
            playback_id: "playback-1".to_string(),
            shared: Arc::new(Shared::new(PlaybackStatus::closed(now()))),
            control,
            thread: None,
        });
        close(&state).await;
        assert_eq!(crate::linux_memory::requests(&state), 1);
    }

    #[test]
    fn a_seek_argument_is_seconds_with_milliseconds() {
        assert_eq!(seek_arg(0), "0.000");
        assert_eq!(seek_arg(61_005), "61.005");
    }
}

//! Plan 157: per-source PCM taps for separate source recordings.
//!
//! The session audio bus writes ONE mixed stereo f32le stream to the Combined
//! recording. When separate source recordings are armed, the bus also offers
//! every written chunk's two ingredients to these taps: the processed
//! microphone (gain/mute applied, as written) and the gained system
//! contribution (zeros while no system slot is attached). Each tap owns a
//! writer thread and a bounded queue, so a stalled ISO muxer can never slow
//! the master bus: the tap drops its chunk and counts it instead. A dropped
//! chunk is owed back as silence in queue order (ahead of the next chunk that
//! does get queued, or at EOF), so the raw f32le byte timeline (FFmpeg dates
//! samples by position) never shifts.
//!
//! The byte cadence is the bus cadence: one chunk per [`crate::session_audio::CHUNK_FRAMES`]
//! frames, written as soon as the bus wrote the Combined chunk. That is the
//! same clock the Combined muxer sees, so each ISO file starts its PCM track at
//! the same instant as the Combined file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Queue depth before a tap drops chunks: 300 × 10 ms = 3 s of PCM. The ISO
/// muxer opens its FIFO within milliseconds of spawning; three seconds covers
/// a cold FFmpeg start on a slow disk without retaining unbounded memory.
#[cfg(not(target_os = "linux"))]
const TAP_QUEUE_CHUNKS: usize = 300;
/// Linux files open their encoders one after the other, up to 2 s each (plan
/// 279 M12): 8 s, about 3 MB.
#[cfg(target_os = "linux")]
const TAP_QUEUE_CHUNKS: usize = 800;
/// One stereo sample pair as the FIFO carries it.
const STEREO_F32_FRAME_BYTES: u64 = 8;
/// Wait for the FIFO reader this long before the tap gives up. Mirrors the
/// bus's own epoch deadline spirit: a muxer that never opened is a failed
/// writer, not a reason to block.
const READER_OPEN_RETRY: Duration = Duration::from_millis(5);
/// `close` drains the queue. A muxer that reads nothing for this long is
/// forced closed: it must not wedge Stop (the caller kills it next, which ends
/// the writer with EPIPE anyway).
const CLOSE_DRAIN_DEADLINE: Duration = Duration::from_secs(5);
/// A slow muxer that still reads gets its sound, up to here.
const CLOSE_DRAIN_CAP: Duration = Duration::from_secs(20);

/// Sound the mix lost ahead of its cursor: thrown away or refused because it
/// ran too far behind. Positions are samples of the bus.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LostSound {
    /// Nothing before this sample was lost.
    from: u64,
    /// Nor from this one on.
    to: u64,
    frames: u64,
}

impl LostSound {
    pub fn add(&mut self, from: u64, frames: u64) {
        if frames > 0 {
            self.from = match self.frames {
                0 => from,
                _ => self.from.min(from),
            };
            self.to = self.to.max(from + frames);
            self.frames += frames;
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.add(other.from, other.frames);
        self.to = self.to.max(other.to);
    }

    /// The most of it that can lie in `from..to`.
    pub fn within(self, from: u64, to: u64) -> Self {
        let (from, to) = (self.from.max(from), self.to.min(to));
        match to.saturating_sub(from).min(self.frames) {
            0 => Self::default(),
            frames => Self { from, to, frames },
        }
    }

    /// Whether a mix at `cursor` has all of it behind itself.
    pub fn passed_by(&self, cursor: u64) -> bool {
        self.to <= cursor
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The part a file ending at `end` can miss.
    fn before(&self, end: u64) -> u64 {
        self.frames.min(end.saturating_sub(self.from))
    }
}

/// What real sound a separate file ended without when Stop forced its tap
/// closed (W427).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundShortfall {
    /// No real sound reached the file before the tap was forced closed.
    NoSound,
    /// Some real sound reached the file, but the last part did not in time.
    MissingEnd,
}

/// Timeline spans (`[from, to)` in 48 kHz frames) where the source was live
/// and unmuted. A source that was absent or muted produces no spans, so a slow
/// stop never warns about missing silence.
#[derive(Debug, Default)]
struct AudibleSpans {
    ranges: Vec<(u64, u64)>,
    at_stop: bool,
}

impl AudibleSpans {
    fn record(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        if let Some(last) = self.ranges.last_mut()
            && last.1 >= from
        {
            last.1 = last.1.max(to);
        } else {
            self.ranges.push((from, to));
        }
    }

    fn frames_in(&self, from: u64, to: u64) -> u64 {
        if from >= to {
            return 0;
        }
        self.ranges
            .iter()
            .filter(|(lo, hi)| *lo < to && *hi > from)
            .map(|(lo, hi)| (*hi).min(to).saturating_sub((*lo).max(from)))
            .sum()
    }
}

/// What a finished file has no sound for, in samples.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MissingAtEnd {
    /// The mix ended before it reached the file's end.
    pub not_reached: u64,
    /// Silent in the file's last part: the mix had it still to write at Stop
    /// and lost it.
    pub lost: u64,
}

impl MissingAtEnd {
    pub fn frames(&self) -> u64 {
        self.not_reached + self.lost
    }
}

/// One queued bus chunk plus the silence owed for chunks dropped right
/// before it, so the writer lays both down in bus order.
struct TapChunk {
    leading_silence_samples: usize,
    samples: Vec<f32>,
}

/// One PCM tap: a FIFO path plus the writer thread feeding it.
pub struct SourceAudioTap {
    path: PathBuf,
    sender: Mutex<Option<mpsc::SyncSender<TapChunk>>>,
    stop: Arc<AtomicBool>,
    offered: Arc<AtomicU64>,
    offered_samples: AtomicU64,
    end_frame: AtomicU64,
    /// Sound the finished file needs, from its start to its last picture.
    needed_frames: AtomicU64,
    dropped: Arc<AtomicU64>,
    /// Samples dropped at `offer` that the writer still owes as silence.
    owed_silence: Arc<AtomicU64>,
    /// Sound of [`SourceAudioTap::offer_rest`] that found the queue full. The
    /// writer sends it last, after the queue and the owed silence.
    late_sound: Arc<Mutex<Vec<f32>>>,
    /// The bus has ended: no more sound will be offered.
    sound_ended: AtomicBool,
    lost: Mutex<LostSound>,
    writer: Mutex<Option<thread::JoinHandle<()>>>,
    failure: Arc<Mutex<Option<String>>>,
    /// The muxer closed the FIFO before the tap did.
    reader_left: Arc<AtomicBool>,
    /// Bytes the FIFO has taken: how `close` sees that the muxer still reads.
    taken_bytes: Arc<AtomicU64>,
    /// `close` gave up on a muxer that stopped reading.
    forced: AtomicBool,
    /// Spans where the source carried real, unmuted sound (W427).
    audible: Mutex<AudibleSpans>,
}

impl std::fmt::Debug for SourceAudioTap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceAudioTap")
            .field("path", &self.path)
            .field("offered", &self.offered.load(Ordering::Relaxed))
            .field("dropped", &self.dropped.load(Ordering::Relaxed))
            .finish()
    }
}

/// Counters a finished tap reports into the session diagnostics/log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceAudioTapReport {
    pub offered_chunks: u64,
    pub dropped_chunks: u64,
}

impl SourceAudioTap {
    /// Spawns the writer thread. The FIFO at `path` must already exist; the
    /// thread opens it once a reader attaches (or `stop` flips).
    pub fn spawn(path: PathBuf, label: &'static str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let offered = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let owed_silence = Arc::new(AtomicU64::new(0));
        let late_sound = Arc::new(Mutex::new(Vec::new()));
        let failure = Arc::new(Mutex::new(None));
        let reader_left = Arc::new(AtomicBool::new(false));
        let taken_bytes = Arc::new(AtomicU64::new(0));
        let (sender, receiver) = mpsc::sync_channel::<TapChunk>(TAP_QUEUE_CHUNKS);
        let writer = {
            let path = path.clone();
            let stop = stop.clone();
            let owed_silence = owed_silence.clone();
            let late_sound = late_sound.clone();
            let failure = failure.clone();
            let reader_left = reader_left.clone();
            let taken_bytes = taken_bytes.clone();
            thread::Builder::new()
                .name(format!("videorc-source-audio-tap-{label}"))
                .spawn(move || {
                    if let Err(error) = run_tap_writer(
                        &path,
                        &stop,
                        receiver,
                        &owed_silence,
                        &late_sound,
                        &taken_bytes,
                        label,
                    ) {
                        if error.kind() == std::io::ErrorKind::BrokenPipe {
                            reader_left.store(true, Ordering::Release);
                        }
                        *failure.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(error.to_string());
                    }
                })
                .ok()
        };
        if writer.is_none() {
            *failure.lock().unwrap_or_else(|p| p.into_inner()) =
                Some("Could not spawn audio tap writer".into());
        }
        Self {
            path,
            sender: Mutex::new(Some(sender)),
            stop,
            offered,
            offered_samples: AtomicU64::new(0),
            end_frame: AtomicU64::new(u64::MAX),
            needed_frames: AtomicU64::new(u64::MAX),
            dropped,
            owed_silence,
            late_sound,
            sound_ended: AtomicBool::new(false),
            lost: Mutex::new(LostSound::default()),
            failure,
            reader_left,
            taken_bytes,
            forced: AtomicBool::new(false),
            audible: Mutex::default(),
            writer: Mutex::new(writer),
        }
    }

    pub fn end_at_frame(&self, frame: u64) {
        self.end_frame.fetch_min(frame, Ordering::AcqRel);
    }

    /// Set with the file's end: from here on a muxer that has this much sound
    /// may leave.
    pub fn file_needs_frames(&self, frames: u64) {
        self.needed_frames.store(frames, Ordering::Release);
    }

    pub fn offered_frames(&self) -> u64 {
        self.offered_samples.load(Ordering::Acquire) / 2
    }

    /// Whether the file still takes sound.
    fn is_open(&self) -> bool {
        self.offered_frames() < self.end_frame.load(Ordering::Acquire)
            && self.terminal_failure().is_none()
            && self
                .sender
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some()
    }

    pub fn sound_ended(&self) -> bool {
        self.sound_ended.load(Ordering::Acquire)
    }

    pub fn was_forced(&self) -> bool {
        self.forced.load(Ordering::Acquire)
    }

    pub fn taken_frames(&self) -> u64 {
        self.taken_bytes.load(Ordering::Acquire) / STEREO_F32_FRAME_BYTES
    }

    /// W427: when `close` had to give up before the file got its remaining
    /// sound, tells whether real unmuted sound is missing past
    /// `threshold_frames` (0.5 s). Absent or muted sources return `None`.
    pub fn forced_sound_shortfall(
        &self,
        end: u64,
        threshold_frames: u64,
    ) -> Option<SoundShortfall> {
        if !self.was_forced() {
            return None;
        }
        let offered = self.offered_frames();
        let delivered = self.taken_frames().min(offered).min(end);
        let audible = self.audible.lock().unwrap_or_else(|p| p.into_inner());
        let received_audible = audible.frames_in(0, delivered);
        let undelivered_audible = audible.frames_in(delivered, offered.min(end));
        let not_reached_audible = if audible.at_stop {
            end.saturating_sub(offered)
        } else {
            0
        };
        let missing_audible = undelivered_audible.saturating_add(not_reached_audible);
        if missing_audible <= threshold_frames {
            return None;
        }
        if received_audible == 0 {
            Some(SoundShortfall::NoSound)
        } else {
            Some(SoundShortfall::MissingEnd)
        }
    }

    /// What a file that ends at sample `end` of the bus has no sound for. Final
    /// once the bus has ended: only then does it say what it lost.
    pub fn missing_at_end(&self, end: u64) -> MissingAtEnd {
        let offered = self.offered_frames();
        MissingAtEnd {
            not_reached: end.saturating_sub(offered),
            lost: self
                .lost
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                // Lost sound the bus never reached is counted above.
                .before(end.min(offered)),
        }
    }

    pub fn terminal_failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// The failure that ends the file at once. After Stop FFmpeg may already
    /// have all its sound and be gone before the file's end is set, so from
    /// then on [`Self::failure_after_end`] judges instead. Reads the failure
    /// before `stop`: one that Stop caused must not look like an earlier one.
    pub fn failure_while_recording(&self, stop: &AtomicBool) -> Option<String> {
        self.terminal_failure()
            .filter(|_| !stop.load(Ordering::Acquire))
    }

    /// The failure once the file's end is set. FFmpeg leaves as soon as it has
    /// the sound for the last picture, often before the tap has written all of
    /// its own. Its exit status and the file's length then tell whether the file
    /// is whole. A muxer that leaves before it has that sound failed. On Linux
    /// those two judge every end, also a forced one: on a computer that can't
    /// keep up FFmpeg may read too slowly for `close`.
    pub fn failure_after_end(&self) -> Option<String> {
        self.failure_after_end_on(cfg!(target_os = "linux"))
    }

    fn failure_after_end_on(&self, linux: bool) -> Option<String> {
        // The error first: the writer sets `reader_left` before it.
        let failure = self.terminal_failure()?;
        let left = self.reader_left.load(Ordering::Acquire);
        let ffmpeg_tells = if linux {
            left || self.forced.load(Ordering::Acquire)
        } else {
            left && self.taken_bytes.load(Ordering::Acquire) / STEREO_F32_FRAME_BYTES
                >= self.needed_frames.load(Ordering::Acquire)
        };
        (!ffmpeg_tells).then_some(failure)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Offers one written chunk. Never blocks: a full queue drops the chunk
    /// and its length is owed back as silence ahead of the next chunk that
    /// does get queued, so the file's sample position keeps tracking the bus
    /// clock.
    #[cfg(test)]
    pub fn offer(&self, samples: &[f32]) {
        self.offer_or_keep(samples, false, true);
    }

    fn offer_audible(&self, samples: &[f32], audible: bool) {
        self.offer_or_keep(samples, false, audible);
    }

    /// [`Self::offer`] for the rest of the sound after the main recording has
    /// its end. The bus renders it far faster than it plays, so a full queue is
    /// no sign of a stalled muxer: what does not fit is kept, not dropped. The
    /// bus bounds how much that can be.
    #[cfg(test)]
    fn offer_rest(&self, samples: &[f32]) {
        self.offer_or_keep(samples, true, true);
    }

    fn offer_rest_audible(&self, samples: &[f32], audible: bool) {
        self.offer_or_keep(samples, true, audible);
    }

    fn offer_or_keep(&self, samples: &[f32], keep_when_full: bool, audible: bool) {
        self.offered.fetch_add(1, Ordering::Relaxed);
        let sender = self.sender.lock().unwrap_or_else(|p| p.into_inner());
        // A file that is closed has all it takes: nothing is dropped.
        let Some(sender) = sender.as_ref() else {
            return;
        };
        let start = self.offered_samples.load(Ordering::Relaxed) / 2;
        let remaining = self.end_frame.load(Ordering::Acquire).saturating_sub(start);
        let frames = (samples.len() / 2) as u64;
        let keep_frames = remaining.min(frames);
        if audible && keep_frames > 0 {
            self.audible
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .record(start, start + keep_frames);
        }
        let mut owned_samples = samples.to_vec();
        let keep = remaining.saturating_mul(2).min(owned_samples.len() as u64) as usize;
        owned_samples[keep..].fill(0.0);
        let mut late = self.late_sound.lock().unwrap_or_else(|p| p.into_inner());
        if late.is_empty() {
            let owed = self.owed_silence.swap(0, Ordering::AcqRel);
            let chunk = TapChunk {
                leading_silence_samples: usize::try_from(owed).unwrap_or(usize::MAX),
                samples: owned_samples,
            };
            match sender.try_send(chunk) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(chunk)) if keep_when_full => {
                    self.owed_silence.fetch_add(owed, Ordering::AcqRel);
                    *late = chunk.samples;
                }
                Err(_) => {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    self.owed_silence
                        .fetch_add(owed + samples.len() as u64, Ordering::AcqRel);
                }
            }
        } else {
            // Behind sound that waits already, or it would overtake it.
            late.extend_from_slice(&owned_samples);
        }
        // Publish coverage after queue/debt ownership, under close's mutex.
        self.offered_samples
            .fetch_add(samples.len() as u64, Ordering::Release);
    }

    pub fn report(&self) -> SourceAudioTapReport {
        SourceAudioTapReport {
            offered_chunks: self.offered.load(Ordering::Relaxed),
            dropped_chunks: self.dropped.load(Ordering::Relaxed),
        }
    }

    /// Closes the queue so the writer drains what it has and exits (EOF on
    /// the FIFO ends the ISO muxer's audio input), then joins it. The drain
    /// is bounded: after [`CLOSE_DRAIN_DEADLINE`] without a read, or at
    /// [`CLOSE_DRAIN_CAP`], the writer is stopped so a muxer that no longer
    /// reads cannot hold the session's Stop.
    pub fn close(&self) -> SourceAudioTapReport {
        drop(self.sender.lock().unwrap_or_else(|p| p.into_inner()).take());
        let writer = self.writer.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(writer) = writer {
            let started = std::time::Instant::now();
            let mut taken = self.taken_bytes.load(Ordering::Acquire);
            let mut last_read = started;
            while !writer.is_finished()
                && last_read.elapsed() < CLOSE_DRAIN_DEADLINE
                && started.elapsed() < CLOSE_DRAIN_CAP
            {
                thread::sleep(Duration::from_millis(2));
                let now_taken = self.taken_bytes.load(Ordering::Acquire);
                if now_taken != taken {
                    (taken, last_read) = (now_taken, std::time::Instant::now());
                }
            }
            if !writer.is_finished() {
                tracing::warn!(
                    "Source audio tap {} did not drain within {:.1}s; forcing it closed",
                    self.path.display(),
                    started.elapsed().as_secs_f32()
                );
                self.forced.store(true, Ordering::Release);
                *self.failure.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some("Audio tap did not drain before its deadline".into());
                self.stop.store(true, Ordering::Release);
            }
            let _ = writer.join();
        }
        self.report()
    }

    pub fn request_abort(&self) {
        self.stop.store(true, Ordering::Release);
        self.sender.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    /// Stops without draining: the queue is abandoned and the writer exits at
    /// its next check. Used when the muxer is already gone.
    pub fn abort(&self) -> SourceAudioTapReport {
        self.request_abort();
        self.close()
    }
}

impl Drop for SourceAudioTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.close();
    }
}

fn run_tap_writer(
    path: &Path,
    stop: &AtomicBool,
    receiver: mpsc::Receiver<TapChunk>,
    owed_silence: &AtomicU64,
    late_sound: &Mutex<Vec<f32>>,
    taken_bytes: &AtomicU64,
    label: &'static str,
) -> std::io::Result<()> {
    let mut file = crate::fifo::open_audio_writer(
        path,
        stop,
        READER_OPEN_RETRY,
        "Source audio tap stopped before its muxer opened the FIFO",
    )?;
    let mut bytes = Vec::new();
    while let Ok(chunk) = receiver.recv() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        bytes.clear();
        bytes.reserve(chunk.samples.len() * 4);
        for sample in &chunk.samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        // Chunks dropped right before this one come back as silence FIRST so
        // this chunk lands at its bus position; the file never runs early.
        if let Err(error) =
            write_silence(&mut file, chunk.leading_silence_samples, stop, taken_bytes)
                .and_then(|()| write_fully(&mut file, &bytes, stop, taken_bytes))
        {
            if error.kind() != std::io::ErrorKind::Interrupted {
                tracing::warn!("Source audio tap ({label}) ended: {error}");
            }
            return Err(error);
        }
    }
    // Chunks dropped after the last queued one still owe their span at EOF.
    let owed = usize::try_from(owed_silence.swap(0, Ordering::AcqRel)).unwrap_or(0);
    if owed > 0 && !stop.load(Ordering::Acquire) {
        write_silence(&mut file, owed, stop, taken_bytes)?;
    }
    let late = std::mem::take(&mut *late_sound.lock().unwrap_or_else(|p| p.into_inner()));
    if !late.is_empty() && !stop.load(Ordering::Acquire) {
        let bytes: Vec<u8> = late
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        write_fully(&mut file, &bytes, stop, taken_bytes)?;
    }
    Ok(())
}

/// Writes owed silence in small pieces: after a pause it can be minutes long.
fn write_silence(
    file: &mut impl Write,
    samples: usize,
    stop: &AtomicBool,
    taken_bytes: &AtomicU64,
) -> std::io::Result<()> {
    const PIECE: [u8; 16 * 1024] = [0; 16 * 1024];
    let mut left = samples.saturating_mul(4);
    while left > 0 {
        let piece = left.min(PIECE.len());
        write_fully(file, &PIECE[..piece], stop, taken_bytes)?;
        left -= piece;
    }
    Ok(())
}

/// Finishes a whole chunk across partial / would-block writes; the FIFO is
/// opened non-blocking so a reader that stops draining never wedges `close`.
fn write_fully(
    file: &mut impl Write,
    bytes: &[u8],
    stop: &AtomicBool,
    taken_bytes: &AtomicU64,
) -> std::io::Result<()> {
    let mut written = 0;
    while written < bytes.len() {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Source audio tap stopped",
            ));
        }
        match file.write(&bytes[written..]) {
            Ok(0) => thread::sleep(Duration::from_millis(1)),
            Ok(count) => {
                written += count;
                taken_bytes.fetch_add(count as u64, Ordering::Release);
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::Interrupted =>
            {
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// The taps a separate-source session arms: the microphone → each Camera file,
/// system → Screen file. A muxer can't share its FIFO, so every Camera file has
/// a tap of its own, in the cameras' order, fed the same samples.
#[derive(Debug, Default)]
pub struct SourceAudioTaps {
    pub microphones: Vec<SourceAudioTap>,
    pub system: Option<SourceAudioTap>,
}

impl SourceAudioTaps {
    pub fn iter(&self) -> impl Iterator<Item = &SourceAudioTap> {
        self.microphones.iter().chain(&self.system)
    }

    /// Closes the taps in order: queued chunks drain, then each FIFO closes
    /// so the muxer's audio input sees EOF. Returns the counters
    /// (microphones, system).
    #[cfg(test)]
    pub fn close_all(&self) -> (Vec<SourceAudioTapReport>, Option<SourceAudioTapReport>) {
        (
            self.microphones.iter().map(SourceAudioTap::close).collect(),
            self.system.as_ref().map(SourceAudioTap::close),
        )
    }

    /// Stops the writers without draining.
    pub fn abort_all(&self) {
        for tap in self.iter() {
            tap.abort();
        }
    }

    /// Offers the bus's written ingredients for one chunk. `system` is `None`
    /// while the bus runs microphone-only; the system tap then receives
    /// silence of the same length so the Screen file's track stays continuous.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn offer_chunk(&self, microphone: &[f32], system: Option<&[f32]>) {
        self.offer_chunk_audible(microphone, true, system, system.is_some());
    }

    /// [`Self::offer_chunk`] with whether each source was live and unmuted.
    pub fn offer_chunk_audible(
        &self,
        microphone: &[f32],
        mic_audible: bool,
        system: Option<&[f32]>,
        system_audible: bool,
    ) {
        self.offer_with(
            SourceAudioTap::offer_audible,
            microphone,
            mic_audible,
            system,
            system_audible,
        );
    }

    /// [`Self::offer_chunk`] after the main recording has its end.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn offer_rest(&self, microphone: &[f32], system: Option<&[f32]>) {
        self.offer_rest_audible(microphone, true, system, system.is_some());
    }

    /// [`Self::offer_rest`] with whether each source was live and unmuted.
    pub fn offer_rest_audible(
        &self,
        microphone: &[f32],
        mic_audible: bool,
        system: Option<&[f32]>,
        system_audible: bool,
    ) {
        self.offer_with(
            SourceAudioTap::offer_rest_audible,
            microphone,
            mic_audible,
            system,
            system_audible,
        );
    }

    fn offer_with(
        &self,
        offer: fn(&SourceAudioTap, &[f32], bool),
        microphone: &[f32],
        mic_audible: bool,
        system: Option<&[f32]>,
        system_audible: bool,
    ) {
        for tap in &self.microphones {
            offer(tap, microphone, mic_audible);
        }
        if let Some(tap) = self.system.as_ref() {
            match system {
                Some(system) => offer(tap, system, system_audible),
                None => offer(tap, &vec![0.0; microphone.len()], false),
            }
        }
    }

    /// Whether each source was live and unmuted when the bus ended at Stop.
    pub fn note_stop_audible(&self, mic_audible: bool, system_audible: bool) {
        for tap in &self.microphones {
            tap.audible
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .at_stop = mic_audible;
        }
        if let Some(tap) = self.system.as_ref() {
            tap.audible
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .at_stop = system_audible;
        }
    }

    /// Whether any file still takes sound.
    pub fn any_open(&self) -> bool {
        self.iter().any(SourceAudioTap::is_open)
    }

    /// Tells each file what its source lost of the sound still owed at Stop.
    pub fn note_lost(&self, microphone: LostSound, system: LostSound) {
        for (taps, lost) in [
            (self.microphones.as_slice(), microphone),
            (self.system.as_slice(), system),
        ] {
            for tap in taps {
                tap.lost
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .merge(lost);
            }
        }
    }

    /// The bus has ended, whichever way: whoever waits for sound stops waiting.
    pub fn end_sound(&self) {
        for tap in self.iter() {
            tap.sound_ended.store(true, Ordering::Release);
        }
    }

    /// Chunks the files have dropped so far.
    pub fn dropped_chunks(&self) -> u64 {
        self.iter().map(|tap| tap.report().dropped_chunks).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// Review of #3633: minutes of silence after a pause are not built as one
    /// block, and every byte of them still goes out.
    #[test]
    fn owed_silence_is_written_in_small_pieces() {
        #[derive(Default)]
        struct Pieces {
            total: usize,
            longest: usize,
        }
        impl Write for Pieces {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                assert!(bytes.iter().all(|byte| *byte == 0));
                self.total += bytes.len();
                self.longest = self.longest.max(bytes.len());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut file = Pieces::default();
        let taken = AtomicU64::new(0);
        // 5 minutes of 48 kHz stereo, and one odd sample.
        let samples = 300 * 48_000 * 2 + 1;
        write_silence(&mut file, samples, &AtomicBool::new(false), &taken).unwrap();
        assert_eq!(file.total, samples * 4);
        assert_eq!(taken.load(Ordering::Acquire), samples as u64 * 4);
        assert!(file.longest <= 16 * 1024);

        let stopped = write_silence(&mut file, 1, &AtomicBool::new(true), &taken);
        assert_eq!(stopped.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    }

    fn queued_test_tap() -> (SourceAudioTap, mpsc::Receiver<TapChunk>) {
        let (sender, receiver) = mpsc::sync_channel(4);
        let tap = SourceAudioTap {
            path: PathBuf::from("unused-cutoff-test"),
            sender: Mutex::new(Some(sender)),
            stop: Arc::new(AtomicBool::new(false)),
            offered: Arc::new(AtomicU64::new(0)),
            offered_samples: AtomicU64::new(0),
            end_frame: AtomicU64::new(u64::MAX),
            needed_frames: AtomicU64::new(u64::MAX),
            dropped: Arc::new(AtomicU64::new(0)),
            owed_silence: Arc::new(AtomicU64::new(0)),
            late_sound: Arc::default(),
            sound_ended: AtomicBool::new(false),
            lost: Mutex::default(),
            writer: Mutex::new(None),
            failure: Arc::new(Mutex::new(None)),
            reader_left: Arc::new(AtomicBool::new(false)),
            taken_bytes: Arc::new(AtomicU64::new(0)),
            forced: AtomicBool::new(false),
            audible: Mutex::default(),
        };
        (tap, receiver)
    }

    #[test]
    fn sound_the_bus_lost_and_never_reached_is_missing_once() {
        let (tap, _receiver) = queued_test_tap();
        tap.offered_samples.store(456_000 * 2, Ordering::Release);
        let end = 480_000;
        for (lost_from, lost_frames, lost) in [
            (456_000, 24_000, 0),
            (446_400, 33_600, 9_600),
            (432_000, 4_800, 4_800),
        ] {
            *tap.lost.lock().unwrap() = LostSound::default();
            tap.lost.lock().unwrap().add(lost_from, lost_frames);
            let missing = tap.missing_at_end(end);
            assert_eq!((missing.not_reached, missing.lost), (24_000, lost));
        }
    }

    /// A file whose source was turned off ends while the take records. The bus
    /// goes on then, so waiting for its end would only cost time.
    #[tokio::test(start_paused = true)]
    async fn only_a_stopped_take_waits_for_the_bus_to_end() {
        use crate::source_iso::{BUS_END_WAIT, wait_for_bus_end_after_stop};
        let (tap, _receiver) = queued_test_tap();
        for (stopped, ended, waits) in [
            (false, false, Duration::ZERO),
            (true, false, BUS_END_WAIT),
            (true, true, Duration::ZERO),
        ] {
            tap.sound_ended.store(ended, Ordering::Release);
            let begun = tokio::time::Instant::now();
            wait_for_bus_end_after_stop(&tap, &AtomicBool::new(stopped)).await;
            let waited = begun.elapsed();
            assert!(
                waited >= waits && waited <= waits + Duration::from_millis(10),
                "stopped {stopped}, ended {ended}: {waited:?}"
            );
        }
    }

    #[tokio::test]
    async fn source_iso_supervisor_waits_for_final_chunk_and_clips_exact_stop_sample() {
        use crate::source_iso::RecordingRole;
        for role in [RecordingRole::Camera, RecordingRole::Screen] {
            let (tap, receiver) = queued_test_tap();
            let elapsed = Duration::from_nanos(3_543_602_083);
            let required = crate::source_iso::source_iso_audio_boundary_frames(role, elapsed, -120);
            // Camera's negative advance cannot consume post-Stop microphone;
            // Screen still owes its delayed, already captured system samples.
            let expected = 170_093
                + if role == RecordingRole::Screen {
                    5_760
                } else {
                    0
                };
            assert_eq!(required, expected);
            tap.offer(&vec![0.25; (required as usize - 480) * 2]);
            let mut wait = std::pin::pin!(crate::source_iso::wait_for_source_iso_audio_boundary(
                &tap,
                required,
                || required
            ));
            assert!(
                futures_util::poll!(wait.as_mut()).is_pending(),
                "the final 10ms chunk is required even though it is less than one video frame"
            );
            tap.offer(&vec![0.5; 960 * 2]);
            tokio::time::timeout(Duration::from_secs(1), wait)
                .await
                .expect("coverage must wake after the final offer")
                .expect("queued PCM covers the committed boundary");
            tap.close();
            assert_eq!(
                receiver.recv().unwrap().samples.len(),
                (required as usize - 480) * 2
            );
            let final_chunk = receiver.recv().unwrap().samples;
            assert!(final_chunk[..480 * 2].iter().all(|sample| *sample == 0.5));
            assert!(final_chunk[480 * 2..].iter().all(|sample| *sample == 0.0));
            assert!(receiver.recv().is_err());
        }
    }

    #[test]
    fn source_iso_tap_clips_at_exact_stereo_frame_and_closed_offers_never_claim_coverage() {
        let (tap, receiver) = queued_test_tap();
        tap.end_at_frame(3);
        tap.offer(&[0.1, 0.2, 0.3, 0.4]);
        tap.offer(&[0.5, 0.6, 0.7, 0.8]);
        assert_eq!(tap.offered_frames(), 4);
        tap.close();
        tap.offer(&[1.0, 1.0]);
        assert_eq!(
            tap.offered_frames(),
            4,
            "closed offers cannot satisfy role readiness"
        );
        assert_eq!(receiver.recv().unwrap().samples, vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(receiver.recv().unwrap().samples, vec![0.5, 0.6, 0.0, 0.0]);
        assert!(receiver.recv().is_err());
    }

    #[test]
    fn tap_writes_offered_chunks_as_f32le_and_reports_counts() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-test-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test");
        tap.offer(&[0.5, -0.5, 0.25, -0.25]);
        tap.offer(&[1.0, 1.0]);
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let report = tap.close();
        let bytes = reader.join().unwrap();
        let samples = bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes(chunk.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(samples, vec![0.5, -0.5, 0.25, -0.25, 1.0, 1.0]);
        assert_eq!(
            report,
            SourceAudioTapReport {
                offered_chunks: 2,
                dropped_chunks: 0
            }
        );
        let _ = crate::fifo::cleanup(&path);
    }

    #[test]
    fn tap_drops_instead_of_blocking_when_no_reader_drains() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-full-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-full");
        let started = std::time::Instant::now();
        for _ in 0..(TAP_QUEUE_CHUNKS + 10) {
            tap.offer(&[0.0; 960]);
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "offer must never block on a missing reader"
        );
        let report = tap.report();
        assert_eq!(report.offered_chunks as usize, TAP_QUEUE_CHUNKS + 10);
        assert!(report.dropped_chunks >= 1, "queue overflow must be counted");
        let _ = tap.abort();
        tap.offer(&[0.0; 960]);
        assert_eq!(
            tap.report().dropped_chunks,
            report.dropped_chunks,
            "a closed file misses nothing"
        );
        let _ = crate::fifo::cleanup(&path);
    }

    #[test]
    fn dropped_chunks_are_paid_back_as_silence_so_the_timeline_never_shifts() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-owed-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-owed");
        // Fill the queue with no reader, then overflow it by two chunks.
        for _ in 0..TAP_QUEUE_CHUNKS {
            tap.offer(&[0.5; 4]);
        }
        tap.offer(&[0.9; 4]);
        tap.offer(&[0.9; 4]);
        assert_eq!(tap.report().dropped_chunks, 2);
        let reader_path = path.clone();
        let (drained_tx, drained_rx) = mpsc::sync_channel(1);
        let (finished_tx, finished_rx) = mpsc::sync_channel(1);
        let reader = thread::spawn(move || {
            let result = (|| -> std::io::Result<Vec<u8>> {
                #[cfg(unix)]
                let mut file = {
                    use std::os::unix::fs::OpenOptionsExt;
                    std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK)
                        .open(reader_path)?
                };
                #[cfg(not(unix))]
                let mut file = std::fs::File::open(reader_path)?;
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let mut bytes = Vec::new();
                let mut acknowledged = false;
                let mut buffer = [0; 4096];
                loop {
                    if std::time::Instant::now() >= deadline {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "tap reader deadline",
                        ));
                    }
                    match file.read(&mut buffer) {
                        Ok(0) if acknowledged => break,
                        Ok(0) => thread::yield_now(),
                        Ok(count) => {
                            bytes.extend_from_slice(&buffer[..count]);
                            if !acknowledged && bytes.len() >= TAP_QUEUE_CHUNKS * 4 * 4 {
                                acknowledged = true;
                                let _ = drained_tx.send(());
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::yield_now()
                        }
                        Err(error) => return Err(error),
                    }
                }
                Ok(bytes)
            })();
            let _ = finished_tx.send(result);
        });
        let drained = drained_rx.recv_timeout(Duration::from_secs(5));
        if drained.is_ok() {
            tap.offer(&[0.7; 4]);
            tap.close();
        } else {
            tap.abort();
        }
        let finished = finished_rx.recv_timeout(Duration::from_secs(12));
        let _ = crate::fifo::cleanup(&path);
        reader.join().unwrap();
        drained.expect("reader acknowledged every initially queued sample");
        let bytes = finished.expect("reader stopped within deadline").unwrap();
        let samples = bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes(chunk.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            samples.len(),
            (TAP_QUEUE_CHUNKS + 3) * 4,
            "every offered chunk occupies its span, dropped ones as silence"
        );
        assert_eq!(
            &samples[TAP_QUEUE_CHUNKS * 4..(TAP_QUEUE_CHUNKS + 2) * 4],
            &[0.0; 8]
        );
        assert_eq!(&samples[(TAP_QUEUE_CHUNKS + 2) * 4..], &[0.7; 4]);
        let _ = crate::fifo::cleanup(&path);
    }

    #[test]
    fn close_is_bounded_when_the_reader_stops_draining() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-wedged-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-wedged");
        // A reader that opens the FIFO and never reads: the writer fills the
        // pipe buffer and then sees WouldBlock forever.
        let reader = std::fs::File::open(&path).unwrap();
        for _ in 0..TAP_QUEUE_CHUNKS {
            tap.offer(&[0.1; 4096]);
        }
        let started = std::time::Instant::now();
        let _ = tap.close();
        assert!(
            started.elapsed() < CLOSE_DRAIN_DEADLINE + Duration::from_secs(2),
            "close must give up on a reader that stopped draining"
        );
        // On Linux FFmpeg's exit and the file's length say whether it is whole.
        assert!(tap.terminal_failure().is_some());
        assert_eq!(tap.failure_after_end().is_none(), cfg!(target_os = "linux"));
        drop(reader);
        let _ = crate::fifo::cleanup(&path);
    }

    /// Lets a muxer take `takes_ms` of sound and leave, with the rest of the
    /// tap's sound still to come. Answers the failure for Linux and for the
    /// other systems.
    #[cfg(unix)]
    fn after_the_reader_left(takes_ms: u64, needs_ms: u64) -> [Option<String>; 2] {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-left-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-left");
        tap.file_needs_frames(needs_ms * 48);
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut bytes = vec![0; (takes_ms * 48 * STEREO_F32_FRAME_BYTES) as usize];
            file.read_exact(&mut bytes).unwrap();
        });
        // 2 s of sound: far more than the pipe holds beyond what the reader takes.
        for _ in 0..200 {
            tap.offer(&[0.1; 960]);
        }
        reader.join().unwrap();
        let _ = tap.close();
        assert!(tap.terminal_failure().is_some(), "the pipe broke");
        let _ = crate::fifo::cleanup(&path);
        [
            tap.failure_after_end_on(true),
            tap.failure_after_end_on(false),
        ]
    }

    #[cfg(unix)]
    #[test]
    fn a_muxer_that_has_the_sound_for_its_last_picture_may_leave() {
        assert_eq!(after_the_reader_left(1_000, 1_000), [None, None]);
    }

    #[cfg(unix)]
    #[test]
    fn a_muxer_that_leaves_before_it_has_the_files_sound_failed() {
        // The pipe itself holds up to 171 ms that the reader never took.
        let [linux, others] = after_the_reader_left(200, 1_000);
        assert_eq!(linux, None, "FFmpeg's exit and the length tell on Linux");
        assert!(others.is_some());
        // Before the file's end is set, no muxer may leave.
        let (tap, _receiver) = queued_test_tap();
        tap.taken_bytes.store(u64::MAX, Ordering::Release);
        tap.reader_left.store(true, Ordering::Release);
        *tap.failure.lock().unwrap() = Some("Broken pipe".into());
        assert!(tap.failure_after_end_on(false).is_some());
    }

    #[test]
    fn a_muxer_that_left_at_stop_is_judged_by_the_files_end() {
        let (tap, _receiver) = queued_test_tap();
        tap.taken_bytes
            .store(48_000 * STEREO_F32_FRAME_BYTES, Ordering::Release);
        tap.reader_left.store(true, Ordering::Release);
        *tap.failure.lock().unwrap() = Some("Broken pipe".into());
        // Before Stop nobody may leave.
        let stop = AtomicBool::new(false);
        assert!(tap.failure_while_recording(&stop).is_some());
        stop.store(true, Ordering::Release);
        assert_eq!(tap.failure_while_recording(&stop), None);
        // Then the file's end decides, and a short sound still fails.
        tap.file_needs_frames(48_000);
        assert_eq!(tap.failure_after_end_on(false), None);
        tap.file_needs_frames(48_001);
        assert!(tap.failure_after_end_on(false).is_some());
    }

    #[tokio::test]
    async fn a_file_that_ends_short_while_its_sound_is_awaited_needs_less_of_it() {
        // The muxer left with 1 s of sound; the file's own end is at 1.1 s.
        for (short, clean) in [(true, true), (false, false)] {
            let (tap, _receiver) = queued_test_tap();
            tap.taken_bytes
                .store(48_000 * STEREO_F32_FRAME_BYTES, Ordering::Release);
            tap.reader_left.store(true, Ordering::Release);
            *tap.failure.lock().unwrap() = Some("Broken pipe".into());
            let asked = std::cell::Cell::new(0);
            // The encoder gives up only after the wait has begun.
            let needed = || {
                asked.set(asked.get() + 1);
                if short && asked.get() > 1 {
                    48_000
                } else {
                    52_800
                }
            };
            let mut wait = std::pin::pin!(crate::source_iso::wait_for_source_iso_audio_boundary(
                &tap, 52_800, needed
            ));
            let first = futures_util::poll!(wait.as_mut());
            if cfg!(target_os = "linux") || clean {
                assert!(first.is_pending(), "it still waits for the bus");
                tap.offer(&vec![0.1; 52_800 * 2]);
                wait.await.expect("the file has all the sound it needs");
            } else {
                assert!(matches!(first, std::task::Poll::Ready(Err(_))));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_wait_for_sound_ends_with_the_bus_and_lasts_while_sound_comes() {
        use crate::source_iso::wait_for_source_iso_audio_boundary as wait_for;
        let taps = || {
            let (tap, receiver) = queued_test_tap();
            let taps = SourceAudioTaps {
                microphones: vec![tap],
                system: None,
            };
            (taps, receiver)
        };
        // The bus ends 1 s short: no reason to wait any longer.
        let (ended, _receiver) = taps();
        let tap = &ended.microphones[0];
        tap.offer(&vec![0.1; 48_000 * 2]);
        ended.end_sound();
        let started = tokio::time::Instant::now();
        wait_for(tap, 96_000, || 96_000).await.unwrap();
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(tap.missing_at_end(96_000).not_reached, 48_000);
        assert_eq!(tap.missing_at_end(48_000).frames(), 0, "its own end counts");

        // A bus that says nothing, and does not end either, is stuck.
        let (silent, _receiver) = taps();
        let started = tokio::time::Instant::now();
        assert!(
            wait_for(&silent.microphones[0], 480, || 480)
                .await
                .unwrap_err()
                .starts_with("Audio bus ended")
        );
        assert!(started.elapsed() >= crate::source_iso::SILENT_BUS_LIMIT);

        // One that is slow, but not stuck.
        let (slow, _receiver) = taps();
        let started = tokio::time::Instant::now();
        let wait = wait_for(&slow.microphones[0], 5 * 480, || 5 * 480);
        let feed = async {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(1_500)).await;
                slow.offer_chunk(&[0.1; 960], None);
            }
        };
        let (waited, ()) = tokio::join!(wait, feed);
        waited.expect("every sample came");
        assert!(started.elapsed() > Duration::from_secs(7));
    }

    #[test]
    fn lost_sound_counts_only_up_to_the_files_own_end() {
        let mut lost = LostSound::default();
        lost.add(9_000, 0);
        lost.add(5_000, 1_000);
        lost.add(4_000, 500);
        assert_eq!(lost.frames(), 1_500);
        assert_eq!(lost.within(5_500, 5_700).frames(), 200);
        assert_eq!(lost.within(6_000, 90_000), LostSound::default());
        assert!(lost.passed_by(6_000) && !lost.passed_by(5_999));
        for (end, missing) in [(3_000, 0), (4_000, 0), (4_200, 200), (90_000, 1_500)] {
            assert_eq!(lost.before(end), missing, "a file that ends at {end}");
        }
    }

    /// The rest of the sound arrives in one burst, far more than the queue
    /// holds: the file gets all of it, in order, behind the silence owed for
    /// what was dropped during the take.
    #[cfg(unix)]
    #[test]
    fn the_rest_of_the_sound_is_never_dropped() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-rest-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-rest");
        // Nobody reads yet, so the queue fills and the take drops three.
        let chunk = |value: usize| [value as f32; 2];
        for value in 0..TAP_QUEUE_CHUNKS + 3 {
            tap.offer(&chunk(value));
        }
        let rest = TAP_QUEUE_CHUNKS * 2;
        for value in 0..rest {
            tap.offer_rest(&chunk(10_000 + value));
        }
        assert_eq!(tap.report().dropped_chunks, 3);
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            std::fs::File::open(reader_path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        });
        tap.close();
        let got: Vec<f32> = reader
            .join()
            .unwrap()
            .chunks_exact(8)
            .map(|frame| f32::from_le_bytes(frame[..4].try_into().unwrap()))
            .collect();
        let wanted: Vec<f32> = (0..TAP_QUEUE_CHUNKS)
            .chain([0; 3])
            .chain(10_000..10_000 + rest)
            .map(|value| value as f32)
            .collect();
        assert_eq!(got, wanted);
        let _ = crate::fifo::cleanup(&path);
    }

    /// An FFmpeg on a computer that can't keep up reads in bursts, and needs
    /// longer than the deadline for all of it: it still gets every sample.
    #[cfg(unix)]
    #[test]
    fn a_slow_reader_gets_all_its_sound() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-slow-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let tap = SourceAudioTap::spawn(path.clone(), "test-slow");
        // Far more than the pipe holds, so the reader's pace is the tap's pace.
        const CHUNK: usize = 4096;
        for _ in 0..200 {
            tap.offer(&[0.1; CHUNK]);
        }
        let all = 200 * CHUNK * 4;
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut got = 0;
            let mut burst = vec![0; all / 4 + 1];
            loop {
                let mut read = 0;
                while read < burst.len() {
                    match file.read(&mut burst[read..]).unwrap() {
                        0 => return got + read,
                        count => read += count,
                    }
                }
                got += read;
                thread::sleep(CLOSE_DRAIN_DEADLINE * 2 / 5);
            }
        });
        let started = std::time::Instant::now();
        tap.close();
        let took = started.elapsed();
        assert_eq!(reader.join().unwrap(), all, "closed after {took:?}");
        assert!(took > CLOSE_DRAIN_DEADLINE, "the reader was slow: {took:?}");
        assert_eq!(tap.terminal_failure(), None);
        let _ = crate::fifo::cleanup(&path);
    }

    #[test]
    fn taps_feed_silence_to_the_system_tap_while_the_bus_is_microphone_only() {
        let path = crate::fifo::transport_path(&format!(
            "videorc-source-audio-tap-silence-{}.f32le",
            uuid::Uuid::new_v4()
        ));
        crate::fifo::create_audio(&path).unwrap();
        let taps = SourceAudioTaps {
            microphones: Vec::new(),
            system: Some(SourceAudioTap::spawn(path.clone(), "test-system")),
        };
        taps.offer_chunk(&[0.3, 0.3, 0.3, 0.3], None);
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            bytes
        });
        taps.system.as_ref().unwrap().close();
        let bytes = reader.join().unwrap();
        assert_eq!(bytes.len(), 16, "four zero samples");
        assert!(bytes.iter().all(|byte| *byte == 0));
        let _ = crate::fifo::cleanup(&path);
    }

    /// W427: forced tap close reports missing real sound above 0.5 s, and
    /// stays quiet when the source was absent, muted, or within 0.5 s.
    #[test]
    fn forced_sound_shortfall_ignores_absent_or_muted_sources_and_short_tails() {
        const THRESHOLD: u64 = 24_000; // 0.5 s at 48 kHz
        let make_tap = |chunks: &[(u64, bool)], taken_frames: u64, forced: bool| {
            let (tap, _receiver) = queued_test_tap();
            let mut cursor = 0_u64;
            for &(frames, audible) in chunks {
                let to = cursor + frames;
                if audible {
                    tap.audible.lock().unwrap().record(cursor, to);
                }
                cursor = to;
            }
            tap.offered_samples.store(cursor * 2, Ordering::Release);
            tap.taken_bytes
                .store(taken_frames * STEREO_F32_FRAME_BYTES, Ordering::Release);
            tap.forced.store(forced, Ordering::Release);
            tap
        };

        // Not forced: never reports a shortfall.
        let unforced = make_tap(&[(96_000, true)], 0, false);
        assert_eq!(unforced.forced_sound_shortfall(96_000, THRESHOLD), None);

        // Forced, but no real sound source or muted the whole take: no notice.
        let silent = make_tap(&[(96_000, false)], 0, true);
        assert_eq!(silent.forced_sound_shortfall(96_000, THRESHOLD), None);

        // Forced after receiving the unmuted first half; second half was muted.
        let muted_tail = make_tap(&[(48_000, true), (48_000, false)], 48_000, true);
        assert_eq!(muted_tail.forced_sound_shortfall(96_000, THRESHOLD), None);

        // Forced with only 0.5 s (24,000 frames) missing: under the threshold.
        let short_tail = make_tap(&[(96_000, true)], 72_000, true);
        assert_eq!(short_tail.forced_sound_shortfall(96_000, THRESHOLD), None);

        // Forced with 0 bytes taken on an unmuted take: no sound.
        let no_sound = make_tap(&[(96_000, true)], 0, true);
        assert_eq!(
            no_sound.forced_sound_shortfall(96_000, THRESHOLD),
            Some(SoundShortfall::NoSound)
        );

        // Forced partway through an unmuted take with > 0.5 s remaining: missing end.
        let missing_end = make_tap(&[(96_000, true)], 48_000, true);
        assert_eq!(
            missing_end.forced_sound_shortfall(96_000, THRESHOLD),
            Some(SoundShortfall::MissingEnd)
        );
    }
}

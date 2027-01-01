//! One normalized PCM timeline per recording/broadcast. Producers may disappear;
//! the sample cursor and downstream transport belong to the session.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

use crate::audio::{AudioFrame, NATIVE_AUDIO_CHANNELS, NATIVE_AUDIO_SAMPLE_RATE};
use crate::source_audio_tap::LostSound;

pub(crate) mod room_tap;

pub const CHUNK_FRAMES: usize = 480;
/// How long one chunk plays, and the longest the idle bus sleeps.
const CHUNK_DURATION: Duration = Duration::from_millis(10);
const _: () = assert!(
    CHUNK_FRAMES as u128 * 1_000 == CHUNK_DURATION.as_millis() * NATIVE_AUDIO_SAMPLE_RATE as u128
);
/// How far ahead of the cursor captured audio may wait, sized in TIME rather
/// than packets so a 128-frame CoreAudio callback (Shure MV7+) gets the same
/// headroom as a 512-frame one (built-in microphone). One second absorbs a
/// bursty FIFO reader (FFmpeg drains the 64 KiB Darwin pipe in ~170 ms gulps)
/// and a slow muxer start without turning captured speech into silence. Memory
/// stays bounded by the producer's 1024-packet channel upstream.
const MAX_BUFFERED_FRAMES: u64 = 48_000;
/// Plan 257 S1 (Linux): how far the output may trail the wall clock while the
/// bus still queues on-time capture for it. Linux FFmpeg encodes the raw
/// bridge itself, and its scheduler reads the audio FIFO only as far as the
/// muxed video has got; a below-realtime encode (a busy box) holds the
/// cursor back for as long as it lasts. With only [`MAX_BUFFERED_FRAMES`] of
/// headroom every buffer was then refused, and the take kept 3.5-6 s of
/// microphone and silence after it (ogre audit, 2026-11-21). Buffers on time
/// by the wall clock now wait for the cursor, up to 20 s (7.7 MB of stereo
/// f32); a source clock running ahead of the wall clock is still refused.
/// macOS and Windows keep their bound: their encoders run beside the bridge.
#[cfg(target_os = "linux")]
const OUTPUT_BACKLOG_FRAMES: u64 = 20 * 48_000;
#[cfg(not(target_os = "linux"))]
const OUTPUT_BACKLOG_FRAMES: u64 = 0;
/// W242: how late the mix may begin and still place every sample captured
/// since the recording's start. All of it waits at the first look, before the
/// cursor has moved; with only [`MAX_BUFFERED_FRAMES`] of room, what lay past
/// the first second was refused. No more than [`MAX_FRAME_AGE`], since older
/// capture is stale anyway: the queue then holds 3 s, 1.2 MB of stereo f32.
const LATE_START_FRAMES: u64 = 2 * 48_000;
/// The wider of the two backlogs: a late start on a stalled output.
const LATE_START_BACKLOG_FRAMES: u64 = if OUTPUT_BACKLOG_FRAMES == 0 {
    LATE_START_FRAMES
} else {
    OUTPUT_BACKLOG_FRAMES
};
/// Contiguous packets are merged until a queued packet reaches this size, so
/// the queue length is independent of the device callback size.
const COALESCE_LIMIT_FRAMES: u64 = 4_800;
/// Frames older than this at ingest are stale. The producer channel holds
/// about 2.7 s of 128-frame packets, so anything older cannot be real time.
const MAX_FRAME_AGE: Duration = Duration::from_secs(2);
/// How far the bus cursor trails the wall clock. Only write timing depends on
/// it: FFmpeg timestamps the bus input by sample count, so a different delay
/// writes the same PCM bytes, later (plan 069 decision 13).
pub const PLAYOUT_DELAY: Duration = Duration::from_millis(50);
/// Sessions on a platform that can capture system audio run the bus with this
/// headroom, fixed at session start whether or not the switch is on. System
/// buffers arrive 22-52 ms after their last sample (S0), so 50 ms would place
/// about 31% of them behind the cursor.
pub const SYSTEM_AUDIO_PLAYOUT_DELAY: Duration = Duration::from_millis(150);
/// Noise reduction reads this far past the chunk it renders. A session whose
/// deadline is [`PLAYOUT_DELAY`] adds it, so turning noise reduction on keeps
/// the same late-arrival budget for the microphone.
pub const MICROPHONE_DENOISE_PLAYOUT_HEADROOM: Duration = Duration::from_micros(
    crate::microphone_denoise::DELAY_SAMPLES as u64 * 1_000_000 / NATIVE_AUDIO_SAMPLE_RATE as u64,
);
const _: () = assert!(
    SYSTEM_AUDIO_PLAYOUT_DELAY.as_micros()
        >= PLAYOUT_DELAY.as_micros() + MICROPHONE_DENOISE_PLAYOUT_HEADROOM.as_micros()
);
/// The enable/disable envelope for a mixed source and the microphone handoff
/// ramp: 5 ms at 48 kHz.
const RAMP_FRAMES: u16 = 240;
/// Peak limiter on the session's output (plan 069 decision 7): -1 dBFS
/// ceiling, instant attack, about 50 ms release. Since plan 200 A2 it runs on
/// every chunk, the microphone-only path included, so a hot microphone is
/// limited instead of hard-clamped at full scale.
const LIMITER_CEILING: f32 = 0.891_250_9;
const LIMITER_RELEASE_FRAMES: f64 = 0.050 * 48_000.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioBusCounters {
    pub captured_frames: u64,
    pub generated_frames: u64,
    pub discarded_frames: u64,
    pub dropped_frames: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioBusStatus {
    pub sample_cursor: u64,
    pub generation: u64,
    pub device_id: Option<String>,
    pub device_name: String,
    pub last_commit: Option<AudioCommitReceipt>,
    pub selected_input: bool,
    pub counters: AudioBusCounters,
}

struct RenderedPcm {
    samples: Vec<f32>,
    captured: Vec<bool>,
}

struct QueuedPcm {
    start: u64,
    samples: Vec<f32>,
}

impl QueuedPcm {
    fn frames(&self) -> u64 {
        (self.samples.len() / usize::from(NATIVE_AUDIO_CHANNELS)) as u64
    }
    fn end(&self) -> u64 {
        self.start + self.frames()
    }
}

pub struct AudioTimeline {
    cursor: u64,
    generation: u64,
    packets: VecDeque<QueuedPcm>,
    counters: AudioBusCounters,
    losses: BusLosses,
    /// How far past the cursor a packet may land: [`MAX_BUFFERED_FRAMES`]
    /// plus the source's bus delay, which places every packet that much
    /// further ahead (plan 069 decision 8). Without it a microphone offset
    /// near its +1000 ms ceiling would land beyond the cap and record silence.
    ahead_limit: u64,
    /// What the source lost of the sound the cursor has yet to reach; from Stop
    /// on, of all the sound that was still owed then.
    lost_ahead: LostSound,
    /// The source's last sample, once Stop has come.
    stops_at: Option<u64>,
    /// The end of the newest packet a mute silenced as a whole, because its
    /// source has no capture times. Its silence says nothing about the
    /// microphone, however long after the mute it plays.
    silenced_to: u64,
}

/// What [`AudioTimeline::push_outcome`] did with one packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PushOutcome {
    Placed,
    /// More than the ahead limit past the cursor. `end` is where the packet
    /// ended on the bus timeline; `frames` were dropped.
    AheadOfCap {
        end: u64,
        frames: u64,
    },
    /// Malformed, from another generation, or wholly overlapping.
    Rejected,
}

/// Why captured audio did not reach the bus, split by cause. Diagnostics only:
/// `AudioBusCounters` stays the renderer contract, this explains its totals in
/// the log when a take loses microphone audio.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BusLosses {
    /// Refused because it landed more than `MAX_BUFFERED_FRAMES` past the cursor.
    pub dropped_ahead_of_cap: u64,
    /// The part of `dropped_ahead_of_cap` that was on time by the wall clock
    /// while the output had fallen behind (plan 076): the reader stalled, the
    /// source did not.
    pub dropped_output_behind: u64,
    /// Refused for a wrong generation, format, or non-finite samples.
    pub dropped_malformed: u64,
    /// The producer's own channel was full when CoreAudio delivered the frame.
    pub producer_queue_full: u64,
    /// Older than `MAX_FRAME_AGE` (or malformed) when the bus ingested it.
    pub discarded_stale: u64,
    /// Captured before the video epoch (pre-roll), never part of the take.
    pub discarded_before_epoch: u64,
    /// Overlapped audio already rendered or queued.
    pub discarded_overlap: u64,
    /// Repeated or non-advancing device timestamps.
    pub discarded_duplicate: u64,
    /// Queued packets discarded when the wall clock moved past the buffer.
    pub discarded_behind_cap: u64,
    /// Chunk frames replaced by silence because the FIFO stayed full for longer
    /// than the chunk was kept ([`OutputStall::chunk_kept_for`]).
    pub stale_written: u64,
    /// Captured since the recording's start, but the bus began too late to
    /// place it (W242). Also counted where it was turned away.
    pub began_late: u64,
}

impl BusLosses {
    fn merge(&mut self, other: BusLosses) {
        self.dropped_ahead_of_cap += other.dropped_ahead_of_cap;
        self.dropped_output_behind += other.dropped_output_behind;
        self.dropped_malformed += other.dropped_malformed;
        self.producer_queue_full += other.producer_queue_full;
        self.discarded_stale += other.discarded_stale;
        self.discarded_before_epoch += other.discarded_before_epoch;
        self.discarded_overlap += other.discarded_overlap;
        self.discarded_duplicate += other.discarded_duplicate;
        self.discarded_behind_cap += other.discarded_behind_cap;
        self.stale_written += other.stale_written;
        self.began_late += other.began_late;
    }
}

impl AudioTimeline {
    pub fn new() -> Self {
        Self {
            cursor: 0,
            generation: 0,
            packets: VecDeque::new(),
            counters: AudioBusCounters::default(),
            losses: BusLosses::default(),
            ahead_limit: MAX_BUFFERED_FRAMES,
            lost_ahead: LostSound::default(),
            stops_at: None,
            silenced_to: 0,
        }
    }

    /// Stop has come, at the source's sample `end`.
    fn stop_at(&mut self, end: u64) {
        if self
            .stops_at
            .replace(self.stops_at.unwrap_or(end))
            .is_none()
        {
            self.lost_ahead = self.lost_ahead.within(self.cursor, end);
        }
    }

    fn note_lost(&mut self, start: u64, frames: u64) {
        let end = self.stops_at.unwrap_or(u64::MAX);
        self.lost_ahead
            .add(start, frames.min(end.saturating_sub(start)));
    }

    /// Widens the ahead-of-cursor cap by the source's bus delay.
    fn with_delay_headroom(mut self, delay_frames: u64) -> Self {
        self.ahead_limit = MAX_BUFFERED_FRAMES.saturating_add(delay_frames);
        self
    }

    pub fn cursor(&self) -> u64 {
        self.cursor
    }
    pub fn counters(&self) -> AudioBusCounters {
        self.counters
    }
    pub fn losses(&self) -> BusLosses {
        self.losses
    }

    /// Candidate pre-roll never enters this queue. A committed generation
    /// starts at the existing cursor, with every old packet discarded.
    pub fn select_generation(&mut self, generation: u64) {
        self.counters.discarded_frames += self.packets.iter().map(QueuedPcm::frames).sum::<u64>();
        self.packets.clear();
        self.generation = generation;
    }

    /// Transfer only accepted post-cutover PCM when a candidate becomes live.
    /// Candidate preparation must not affect the active source's health.
    fn record_buffered_capture_evidence(
        &self,
        stats: &AudioCaptureStats,
        totals: &AudioCaptureStats,
    ) {
        for packet in &self.packets {
            let peak = packet
                .samples
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
            stats.record_capture_evidence(packet.frames(), peak);
            totals.record_capture_evidence(packet.frames(), peak);
        }
    }

    pub fn discard_before(&mut self, floor: u64) {
        while let Some(packet) = self.packets.front_mut() {
            if packet.start >= floor {
                break;
            }
            let frames = floor.saturating_sub(packet.start).min(packet.frames());
            let end = self.stops_at.unwrap_or(u64::MAX);
            self.lost_ahead
                .add(packet.start, frames.min(end.saturating_sub(packet.start)));
            self.counters.discarded_frames += frames;
            self.losses.discarded_behind_cap += frames;
            if frames == packet.frames() {
                self.packets.pop_front();
            } else {
                packet.samples.drain(..frames as usize * 2);
                packet.start += frames;
                break;
            }
        }
    }

    pub fn push(&mut self, generation: u64, start: u64, frame: AudioFrame) -> bool {
        self.push_outcome(generation, start, frame) == PushOutcome::Placed
    }

    /// [`Self::push`], saying why a packet did not reach the queue.
    fn push_outcome(&mut self, generation: u64, start: u64, frame: AudioFrame) -> PushOutcome {
        let ceiling = self.cursor.saturating_add(self.ahead_limit);
        self.push_below(generation, start, frame, ceiling)
    }

    /// The highest sample a packet may end at. A cursor that keeps pace gets
    /// the usual ahead limit; one that trails the wall clock may queue on-time
    /// capture up to the backlog past it (plan 257 S1, W242).
    fn ahead_ceiling(&self, backlog: Backlog) -> u64 {
        let ceiling = self.cursor.saturating_add(self.ahead_limit);
        let on_time = backlog.wall_cursor.saturating_add(self.ahead_limit);
        ceiling.max(on_time.min(ceiling.saturating_add(backlog.frames)))
    }

    /// [`Self::push_outcome`] against [`Self::ahead_ceiling`].
    fn push_outcome_at(
        &mut self,
        generation: u64,
        start: u64,
        frame: AudioFrame,
        backlog: Backlog,
    ) -> PushOutcome {
        let ceiling = self.ahead_ceiling(backlog);
        self.push_below(generation, start, frame, ceiling)
    }

    fn push_below(
        &mut self,
        generation: u64,
        start: u64,
        frame: AudioFrame,
        ceiling: u64,
    ) -> PushOutcome {
        let frames = frame.frame_count() as u64;
        if generation != self.generation
            || frame.sample_rate != NATIVE_AUDIO_SAMPLE_RATE
            || frame.channels != NATIVE_AUDIO_CHANNELS
            || !frame.samples.len().is_multiple_of(2)
            || frame.samples.iter().any(|sample| !sample.is_finite())
        {
            self.counters.dropped_frames += frames;
            self.losses.dropped_malformed += frames;
            return PushOutcome::Rejected;
        }
        let floor = self
            .packets
            .back()
            .map_or(self.cursor, |packet| packet.end().max(self.cursor));
        let trim = floor.saturating_sub(start).min(frames);
        self.counters.discarded_frames += trim;
        self.losses.discarded_overlap += trim;
        if trim == frames {
            return PushOutcome::Rejected;
        }
        let start = start + trim;
        let frames = frames - trim;
        // The only ceiling is time ahead of the cursor. A packet count would
        // give a 128-frame callback device a fraction of the headroom.
        let end = start.saturating_add(frames);
        if end > ceiling {
            self.counters.dropped_frames += frames;
            self.losses.dropped_ahead_of_cap += frames;
            self.note_lost(start, frames);
            return PushOutcome::AheadOfCap { end, frames };
        }
        let samples = &frame.samples[(trim as usize * 2)..];
        if let Some(back) = self.packets.back_mut()
            && back.end() == start
            && back.frames() < COALESCE_LIMIT_FRAMES
        {
            back.samples.extend_from_slice(samples);
        } else {
            self.packets.push_back(QueuedPcm {
                start,
                samples: samples.to_vec(),
            });
        }
        PushOutcome::Placed
    }

    /// Plan 076: a packet refused ahead of the cursor, but whose end lies
    /// within the ahead limit of where the cursor would be if the output kept
    /// pace with the wall clock (`wall_cursor`), was on time. The output fell
    /// behind, not the source. Counted as `dropped_output_behind`.
    fn on_time_by_wall_clock(&mut self, end: u64, frames: u64, wall_cursor: u64) -> bool {
        if end > wall_cursor.saturating_add(self.ahead_limit) {
            return false;
        }
        self.losses.dropped_output_behind += frames;
        true
    }

    /// W242: a packet the bus refused as too old, or beyond the room of a late
    /// start. What it captured since the recording's start would be in the
    /// recording had the bus begun in time.
    fn note_began_late(&mut self, captured_at: Instant, frames: u64, epoch: Instant) {
        let since_start = wall_cursor_at(captured_at, epoch, Duration::ZERO);
        self.losses.began_late += frames.min(since_start);
    }

    /// Exactly one chunk is emitted, including intentional/loss silence. The
    /// caller controls pacing; pressure cannot reset or advance this cursor
    /// without emitting the corresponding PCM interval.
    #[cfg(test)]
    pub fn render_chunk(&mut self) -> Vec<f32> {
        self.render_with_provenance().samples
    }

    fn account_prepared_chunk(&mut self, raw: &mut RenderedPcm, captured: &[bool]) {
        for (actual, prepared) in raw.captured.iter_mut().zip(captured) {
            if *actual && !*prepared {
                self.counters.captured_frames -= 1;
                self.counters.generated_frames += 1;
                self.counters.discarded_frames += 1;
                *actual = false;
            }
        }
    }

    fn account_stale_chunk(&mut self, chunk: &RenderedPcm, stale_from: Option<usize>) {
        if let Some(from) = stale_from {
            let captured = chunk
                .captured
                .iter()
                .skip(from)
                .filter(|captured| **captured)
                .count() as u64;
            self.counters.captured_frames -= captured;
            self.counters.generated_frames += captured;
            self.counters.discarded_frames += captured;
        }
    }

    /// Copy source PCM without advancing the output cursor. RNNoise needs two
    /// future hops; the bus's existing playout headroom supplies them.
    fn peek_source(&self, start: u64, horizon: Option<u64>) -> RenderedPcm {
        let end = (start + CHUNK_FRAMES as u64).min(horizon.unwrap_or(u64::MAX));
        let mut output = RenderedPcm {
            samples: vec![0.0; CHUNK_FRAMES * 2],
            captured: vec![false; CHUNK_FRAMES],
        };
        for packet in &self.packets {
            let from = packet.start.max(start);
            let to = packet.end().min(end);
            if from >= to {
                continue;
            }
            let input = ((from - packet.start) * 2) as usize;
            let offset = ((from - start) * 2) as usize;
            let length = ((to - from) * 2) as usize;
            output.samples[offset..offset + length]
                .copy_from_slice(&packet.samples[input..input + length]);
            output.captured[(from - start) as usize..(to - start) as usize].fill(true);
        }
        output
    }

    fn render_with_provenance(&mut self) -> RenderedPcm {
        if self.stops_at.is_none() && self.lost_ahead.passed_by(self.cursor) {
            self.lost_ahead = LostSound::default();
        }
        let end = self.cursor + CHUNK_FRAMES as u64;
        let mut output = vec![0.0; CHUNK_FRAMES * 2];
        let mut provenance = vec![false; CHUNK_FRAMES];
        let mut captured = 0;
        while let Some(packet) = self.packets.front_mut() {
            if packet.start >= end {
                break;
            }
            let from = packet.start.max(self.cursor);
            let to = packet.end().min(end);
            if from < to {
                let source_offset = ((from - packet.start) * 2) as usize;
                let output_offset = ((from - self.cursor) * 2) as usize;
                let length = ((to - from) * 2) as usize;
                output[output_offset..output_offset + length]
                    .copy_from_slice(&packet.samples[source_offset..source_offset + length]);
                provenance[(from - self.cursor) as usize..(to - self.cursor) as usize].fill(true);
                captured += to - from;
            }
            if packet.end() <= end {
                self.packets.pop_front();
            } else {
                let consumed = ((end - packet.start) * 2) as usize;
                packet.samples.drain(..consumed);
                packet.start = end;
                break;
            }
        }
        self.cursor = end;
        self.counters.captured_frames += captured;
        self.counters.generated_frames += CHUNK_FRAMES as u64 - captured;
        RenderedPcm {
            samples: output,
            captured: provenance,
        }
    }
}

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{
    AudioCaptureStats, AudioProcessingSettings, AudioProcessingSettingsHandle, FoldPlan,
    NativeAudioInputState, NativeAudioSource, VoiceFold, fold_interleaved_f32,
    fold_interleaved_f32_into,
};
use crate::microphone_reference::{
    MicrophoneReference, ReferenceHearing, microphone_reference_window,
};
use crate::session_epoch::SessionEpoch;
use crate::sound_mix::{SoundVoices, VoiceStart};

const WRITE_DEADLINE: Duration = Duration::from_secs(5);
/// How long one chunk may wait on a FIFO that accepts no PCM before the
/// output counts as wedged. FFmpeg reads the session audio and the video in
/// one process, so the audio waits as long as the video writers do (plan
/// 087). Five seconds ended the audio during a six-second freeze the video
/// waited out: FFmpeg saw its audio input end, `apad` filled the `-shortest`
/// queue with silence, and FFmpeg exited about 20 s later with ENOSPC, taking
/// the recording and the stream with it (ogre, 2026-11-04 and 2026-11-06).
/// Stop still ends a blocked write at once, and its drain has its own deadline.
const OUTPUT_WRITE_DEADLINE: Duration = crate::encoder_bridge::OUTPUT_WEDGED_TIMEOUT;
/// A chunk keeps its sound for this long at least while the FIFO is full.
const CHUNK_KEPT_AT_LEAST: Duration = Duration::from_millis(100);
const EPOCH_DEADLINE: Duration = Duration::from_secs(30);
static OWNED_WRITERS: AtomicU64 = AtomicU64::new(0);

/// A timed-out native close keeps its writer/producer owned by the original
/// thread. It cannot publish PCM after stop, and admission can observe this
/// fence rather than repeatedly opening devices behind a stuck cleanup.
/// System-audio producers live in their own pool and are never counted here.
pub fn cleanup_pending(standby_owners: u64) -> bool {
    OWNED_WRITERS.load(Ordering::Acquire) != 0
        || OWNED_PRODUCERS.load(Ordering::Acquire) > standby_owners
}

/// Capture-only room admission waits for actual owned producers to exit.
pub(crate) fn room_microphone_producers() -> u64 {
    OWNED_PRODUCERS.load(Ordering::Acquire)
}

pub(crate) fn room_microphone_cleanup_ready() -> bool {
    wait_for_producer_cleanup(&OWNED_PRODUCERS, Instant::now() + Duration::from_secs(5))
        && OWNED_WRITERS.load(Ordering::Acquire) == 0
}

const PRODUCER_LIMIT: u64 = 2;
static OWNED_PRODUCERS: AtomicU64 = AtomicU64::new(0);
/// Plan 069 decision 11: one system-audio producer at a time, in a pool and
/// owned counter of its own, so it never blocks microphone admission or a
/// microphone hot-swap (which needs both microphone slots).
const SYSTEM_PRODUCER_LIMIT: u64 = 1;
static OWNED_SYSTEM_PRODUCERS: AtomicU64 = AtomicU64::new(0);

/// What a bus source is. The microphone is folded to centered mono with the
/// user's gain and mute; system audio keeps its stereo image and has a gain
/// only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceRole {
    Microphone,
    System,
}
impl SourceRole {
    const fn producer_limit(self) -> u64 {
        match self {
            Self::Microphone => PRODUCER_LIMIT,
            Self::System => SYSTEM_PRODUCER_LIMIT,
        }
    }
    fn owned(self) -> &'static AtomicU64 {
        match self {
            Self::Microphone => &OWNED_PRODUCERS,
            Self::System => &OWNED_SYSTEM_PRODUCERS,
        }
    }
    const fn label(self) -> &'static str {
        match self {
            Self::Microphone => "Microphone",
            Self::System => "System audio",
        }
    }
    const fn busy_message(self) -> &'static str {
        match self {
            Self::Microphone => {
                "A microphone is still opening or closing; wait for its cleanup before retrying."
            }
            Self::System => {
                "System audio is still opening or closing; wait for its cleanup before retrying."
            }
        }
    }
}
/// A producer pool is full because an earlier capture is still opening or
/// closing. Typed so a caller can wait for that cleanup instead of failing
/// (the System audio switch retries across a just-detached capture); the
/// message is unchanged.
#[derive(Debug)]
pub struct ProducerPoolBusy(&'static str);
impl std::fmt::Display for ProducerPoolBusy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}
impl std::error::Error for ProducerPoolBusy {}

static PRODUCER_CLOSED: OnceLock<(std::sync::Mutex<()>, std::sync::Condvar)> = OnceLock::new();
fn wait_for_producer_cleanup(count: &AtomicU64, deadline: Instant) -> bool {
    wait_for_producer_cleanup_to(count, 0, deadline)
}

/// Waits until at most `kept` producers remain on `count`: a bus that handed
/// its microphone to the next session (#1068) waits only for the rest.
fn wait_for_producer_cleanup_to(count: &AtomicU64, kept: u64, deadline: Instant) -> bool {
    let (mutex, closed) = PRODUCER_CLOSED.get_or_init(Default::default);
    let mut guard = mutex.lock().unwrap_or_else(|p| p.into_inner());
    while count.load(Ordering::Acquire) > kept {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let (next, _) = closed
            .wait_timeout(guard, remaining)
            .unwrap_or_else(|p| p.into_inner());
        guard = next;
    }
    true
}

#[cfg(not(test))]
static PLATFORM_PRODUCER_POOL: OnceLock<Arc<AtomicU64>> = OnceLock::new();
#[cfg(not(test))]
static PLATFORM_SYSTEM_PRODUCER_POOL: OnceLock<Arc<AtomicU64>> = OnceLock::new();
struct ProducerPermit {
    local: Arc<AtomicU64>,
    platform: Arc<AtomicU64>,
    role: SourceRole,
}
impl ProducerPermit {
    fn acquire(local: Arc<AtomicU64>) -> anyhow::Result<Self> {
        Self::acquire_role(SourceRole::Microphone, local)
    }
    fn acquire_role(role: SourceRole, local: Arc<AtomicU64>) -> anyhow::Result<Self> {
        #[cfg(not(test))]
        let platform = match role {
            SourceRole::Microphone => &PLATFORM_PRODUCER_POOL,
            SourceRole::System => &PLATFORM_SYSTEM_PRODUCER_POOL,
        }
        .get_or_init(|| Arc::new(AtomicU64::new(0)))
        .clone();
        #[cfg(test)]
        let platform = local.clone(); // Independent unit sessions do not share devices.
        Self::acquire_in_role(role, local, platform)
    }
    #[cfg(test)]
    fn acquire_in(local: Arc<AtomicU64>, platform: Arc<AtomicU64>) -> anyhow::Result<Self> {
        Self::acquire_in_role(SourceRole::Microphone, local, platform)
    }
    // Rust 1.99 renames fetch_update to try_update; release builds still use 1.98.
    #[allow(deprecated)]
    fn acquire_in_role(
        role: SourceRole,
        local: Arc<AtomicU64>,
        platform: Arc<AtomicU64>,
    ) -> anyhow::Result<Self> {
        platform
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < role.producer_limit()).then_some(count + 1)
            })
            .map_err(|_| anyhow::Error::new(ProducerPoolBusy(role.busy_message())))?;
        if !Arc::ptr_eq(&local, &platform) {
            local.fetch_add(1, Ordering::AcqRel);
        }
        role.owned().fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            local,
            platform,
            role,
        })
    }
}
impl Drop for ProducerPermit {
    fn drop(&mut self) {
        let (mutex, closed) = PRODUCER_CLOSED.get_or_init(Default::default);
        let _guard = mutex.lock().unwrap_or_else(|p| p.into_inner());
        self.platform.fetch_sub(1, Ordering::AcqRel);
        if !Arc::ptr_eq(&self.local, &self.platform) {
            self.local.fetch_sub(1, Ordering::AcqRel);
        }
        self.role.owned().fetch_sub(1, Ordering::AcqRel);
        closed.notify_all();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProducerCompletion {
    Running,
    Closed,
    Panicked,
}

struct CompletionGuard {
    state: tokio::sync::watch::Sender<ProducerCompletion>,
    closed: mpsc::SyncSender<ProducerCompletion>,
}
impl Drop for CompletionGuard {
    fn drop(&mut self) {
        let state = if thread::panicking() {
            ProducerCompletion::Panicked
        } else {
            ProducerCompletion::Closed
        };
        self.state.send_replace(state);
        let _ = self.closed.send(state);
    }
}
struct CompletionTicket {
    state: tokio::sync::watch::Receiver<ProducerCompletion>,
    closed: mpsc::Receiver<ProducerCompletion>,
}
impl CompletionTicket {
    fn running(&self) -> bool {
        *self.state.borrow() == ProducerCompletion::Running
    }
}
fn completion_channel() -> (CompletionGuard, CompletionTicket) {
    let (state_tx, state_rx) = tokio::sync::watch::channel(ProducerCompletion::Running);
    let (closed_tx, closed_rx) = mpsc::sync_channel(1);
    (
        CompletionGuard {
            state: state_tx,
            closed: closed_tx,
        },
        CompletionTicket {
            state: state_rx,
            closed: closed_rx,
        },
    )
}

struct ManagedProducer {
    device_id: String,
    device_name: String,
    receiver: Option<mpsc::Receiver<AudioFrame>>,
    stats: Arc<AudioCaptureStats>,
    stop: Option<mpsc::Sender<()>>,
    completion: Option<CompletionTicket>,
    /// The capture's stop-cause slot, when it has one: why a stopped capture
    /// stopped (#3214: a field loss said only "stopped after 8.3 seconds").
    /// Only a cause that ended the capture fills it, never a diagnostic it
    /// printed while PCM kept flowing.
    stop_cause: Option<ProducerFailure>,
    #[cfg(debug_assertions)]
    caption_injector: Option<crate::audio::CaptionContractTestAudioInjector>,
}
impl ManagedProducer {
    /// What ended the capture, as it recorded it, if anything.
    fn stop_reason(&self) -> Option<String> {
        self.stop_cause
            .as_ref()
            .and_then(|failure| failure.lock().unwrap_or_else(|p| p.into_inner()).clone())
    }
    fn retire(mut self) -> CompletionTicket {
        self.stop.take();
        self.completion.take().expect("owned completion receipt")
    }
}
impl Drop for ManagedProducer {
    fn drop(&mut self) {
        self.stop.take();
    }
}

struct OpenCancellation(Option<Arc<AtomicBool>>);
impl OpenCancellation {
    fn disarm(&mut self) {
        self.0.take();
    }
}
impl Drop for OpenCancellation {
    fn drop(&mut self) {
        if let Some(cancelled) = self.0.take() {
            cancelled.store(true, Ordering::Release);
        }
    }
}

/// Shared failure slot a capture owner fills when its platform reports that
/// the stream died (the worker's `CapturedInput::failure`, the SCStream
/// `didStopWithError`, WASAPI `AUDCLNT_E_DEVICE_INVALIDATED`).
pub type ProducerFailure = Arc<std::sync::Mutex<Option<String>>>;

/// An opened capture handed to the bus: a receiver of normalized 48 kHz
/// stereo interleaved f32 `AudioFrame`s (`timestamp_micros` on the device
/// clock, `captured_at` = the END of the packet), its stats, a failure slot,
/// and the owner whose Drop closes the device.
pub struct ProducerSource {
    device_id: String,
    device_name: String,
    receiver: mpsc::Receiver<AudioFrame>,
    stats: Arc<AudioCaptureStats>,
    _owner: Box<dyn Send>,
    failure: Option<Arc<std::sync::Mutex<Option<String>>>>,
    /// The capture worker's last stderr lines (plan 195 S1); only a worker
    /// source has them.
    stderr_tail: Option<crate::audio_capture_adapter::StderrTail>,
    /// What ended the capture, for the loss log (#3214): the worker's
    /// stop-cause slot, which an FFmpeg diagnostic never fills, or a system
    /// capture's failure slot, which only its platform's stream death fills.
    stop_cause: Option<ProducerFailure>,
    #[cfg(debug_assertions)]
    caption_injector: Option<crate::audio::CaptionContractTestAudioInjector>,
}
impl ProducerSource {
    fn native(mut source: NativeAudioSource) -> Self {
        Self {
            device_id: format!("microphone:coreaudio:{}", source.device_id),
            device_name: source.device_name.clone(),
            receiver: source
                .receiver
                .take()
                .expect("native receiver before transfer"),
            stats: source.stats_handle(),
            #[cfg(debug_assertions)]
            caption_injector: source.caption_contract_test_injector.clone(),
            _owner: Box::new(source),
            failure: None,
            stderr_tail: None,
            stop_cause: None,
        }
    }
    fn worker(device_id: String, source: crate::audio_capture_adapter::CapturedInput) -> Self {
        Self {
            device_id,
            device_name: source.device_name,
            receiver: source.receiver,
            stats: source.stats,
            _owner: source.owner,
            failure: Some(source.failure),
            stderr_tail: Some(source.stderr_tail),
            stop_cause: Some(source.stop_cause),
            #[cfg(debug_assertions)]
            caption_injector: None,
        }
    }
    /// The worker's redacted stderr tail, when it printed anything.
    fn worker_stderr_tail(&self) -> Option<String> {
        self.stderr_tail
            .as_ref()
            .and_then(|tail| tail.lock().unwrap_or_else(|p| p.into_inner()).render())
    }
    /// Plan 069 S2: adapt a system-audio capture (S3's
    /// `system_audio_capture.rs` handle on macOS, S8's WASAPI loopback on
    /// Windows) for [`SystemAudioHandle::prepare`]. The bus never retires it
    /// for silence; it retires only when `failure` is filled or the receiver
    /// disconnects.
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
    pub fn system(
        device_id: String,
        device_name: String,
        receiver: mpsc::Receiver<AudioFrame>,
        stats: Arc<AudioCaptureStats>,
        failure: ProducerFailure,
        owner: Box<dyn Send>,
    ) -> Self {
        Self {
            device_id,
            device_name,
            receiver,
            stats,
            _owner: owner,
            stop_cause: Some(failure.clone()),
            failure: Some(failure),
            stderr_tail: None,
            #[cfg(debug_assertions)]
            caption_injector: None,
        }
    }
    fn failure_reason(&self, fallback: &str) -> String {
        self.failure
            .as_ref()
            .and_then(|failure| failure.lock().unwrap_or_else(|p| p.into_inner()).clone())
            .unwrap_or_else(|| fallback.into())
    }
    fn into_managed(
        self,
        stop: mpsc::Sender<()>,
        completion: CompletionTicket,
    ) -> (ManagedProducer, Box<dyn Send>) {
        (
            ManagedProducer {
                device_id: self.device_id,
                device_name: self.device_name,
                receiver: Some(self.receiver),
                stats: self.stats,
                stop: Some(stop),
                completion: Some(completion),
                stop_cause: self.stop_cause,
                #[cfg(debug_assertions)]
                caption_injector: self.caption_injector,
            },
            self._owner,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnerPhase {
    BeforeOpened,
    BeforeReady,
}
type OwnerTask = Box<dyn FnOnce() + Send>;
fn spawn_owner(task: OwnerTask) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("microphone-owner".into())
        .spawn(task)
}
fn spawn_system_owner(task: OwnerTask) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("system-audio-owner".into())
        .spawn(task)
}

async fn prepare_native_with_readiness(
    device_id: u32,
    cancelled: Arc<AtomicBool>,
    count: Arc<AtomicU64>,
    require_readiness: bool,
) -> anyhow::Result<ManagedProducer> {
    prepare_producer_with(
        move || {
            // Enumeration and open share the limited owner's five-second budget.
            #[cfg(debug_assertions)]
            let fixture = device_id == crate::audio::CAPTION_CONTRACT_TEST_DEVICE_ID
                || (device_id == crate::audio::CAPTION_CONTRACT_TEST_DEVICE_ID - 1
                    && std::env::var("VIDEORC_LIVE_SOURCE_SWITCH_TEST").as_deref() == Ok("1"));
            #[cfg(not(debug_assertions))]
            let fixture = false;
            // Plan 254 S7: the saved id may be from an earlier device list.
            // CoreAudio hands its ids out again, so the microphone is found
            // by what the id named (UID, then a unique exact name) before it
            // is called missing. The requested id and CoreAudio's list are
            // logged when nothing matches.
            let open_id = if fixture {
                device_id
            } else {
                match crate::microphone_identity::current_device_id(device_id) {
                    Ok(open_id) => open_id,
                    Err(_) => anyhow::bail!(
                        "The selected microphone is missing or its identity is ambiguous."
                    ),
                }
            };
            crate::audio::start_native_audio_source(open_id, AudioProcessingSettings::default())
                .map(|mut source| {
                    // The session keeps naming the microphone as it was
                    // asked for: the id the renderer holds and compares.
                    source.device_id = device_id;
                    ProducerSource::native(source)
                })
        },
        cancelled,
        count,
        spawn_owner,
        |_| {},
        require_readiness,
    )
    .await
}

/// How long opening a microphone may take before the session gives up on
/// it. On Windows this includes the capture worker's protocol and DirectShow
/// inventory probes (cached after the first run); a busy laptop needed more
/// than the old 5 s and lost its microphone (plan 065, A2). Elsewhere opening
/// is a single in-process call.
const MICROPHONE_OPEN_BUDGET: Duration = if cfg!(target_os = "windows") {
    Duration::from_secs(15)
} else {
    Duration::from_secs(5)
};
/// How long opening a system-audio capture may take (PR #477 review). The
/// macOS start (`SystemAudioCapture::start`) may take up to its 12 s start
/// budget, and a start that gives up then spends up to its 3 s stop budget
/// closing what it opened, all inside `open`. The owner must be given both,
/// or a slow first start reads as unavailable while its capture still holds
/// the one system pool slot, and the retry then fails as `ProducerPoolBusy`.
const SYSTEM_AUDIO_OPEN_BUDGET: Duration = Duration::from_secs(15);

impl SourceRole {
    const fn open_budget(self) -> Duration {
        match self {
            Self::Microphone => MICROPHONE_OPEN_BUDGET,
            Self::System => SYSTEM_AUDIO_OPEN_BUDGET,
        }
    }
}

#[derive(Debug)]
struct PreparationCleanupPending(String);
impl std::fmt::Display for PreparationCleanupPending {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} Capture cleanup remains quarantined; retry after it closes.",
            self.0
        )
    }
}
impl std::error::Error for PreparationCleanupPending {}

/// How long a microphone may take, after its open returned, to deliver the
/// first frame the bus can accept. CoreAudio and Pulse deliver well inside
/// this; see [`microphone_readiness_budget`] for DirectShow (plan 195).
const MICROPHONE_READINESS_BUDGET: Duration = Duration::from_secs(2);

/// Plan 195 S2: a laptop DSP microphone over DirectShow (the tester's Cirrus
/// Logic on an Iris Xe) took longer than 2 s to deliver its first buffer, and
/// the same device needed 4.8–7.2 s to start inside FFmpeg's graph. The
/// fallback that followed cost the user live microphone switching and system
/// audio on every take. A slow microphone keeps the capture worker; only one
/// that never delivers falls back. `recording.rs` adds this to FFmpeg's
/// output-startup deadline when the fallback does keep a direct device input.
pub(crate) const DSHOW_MICROPHONE_READINESS_BUDGET: Duration = Duration::from_secs(10);

/// The readiness budget a microphone gets by its protocol: DirectShow the
/// laptop budget, everything else the standard 2 s.
pub(crate) fn microphone_readiness_budget(device_id: &str) -> Duration {
    if crate::audio::parse_windows_dshow_microphone_id(device_id).is_some() {
        DSHOW_MICROPHONE_READINESS_BUDGET
    } else {
        MICROPHONE_READINESS_BUDGET
    }
}

/// Plan 195 Part W: test-only controls for Windows testers (W3 cases B and
/// C). Honored only with `VIDEORC_ENABLE_SMOKE_RPC=1`, in packaged builds
/// too, because testers run CI installers. Read once per open, never in a
/// hot loop.
pub(crate) const TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_ENV: &str =
    "VIDEORC_TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_MS";
pub(crate) const TEST_CAPTURE_WORKER_FAIL_ENV: &str = "VIDEORC_TEST_CAPTURE_WORKER_FAIL";
const INJECTED_WORKER_READINESS_FAILURE: &str =
    "Injected capture-worker readiness failure (VIDEORC_TEST_CAPTURE_WORKER_FAIL=1)";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CaptureWorkerTestFaults {
    /// Discard the worker's frames for this long after the open, so
    /// readiness sees its first fresh frame then (the slow laptop microphone).
    first_pcm_delay: Option<Duration>,
    /// Fail readiness at once, which drives the backup capture.
    fail: bool,
}

/// The faults the environment asks for. Without the smoke-RPC gate both
/// variables are inert; with it, a malformed delay is an error the tester
/// sees, not a silently ignored setting.
fn capture_worker_test_faults(
    smoke_rpc: Option<&str>,
    first_pcm_delay_ms: Option<&str>,
    fail: Option<&str>,
) -> Result<CaptureWorkerTestFaults, String> {
    if smoke_rpc != Some("1") {
        return Ok(CaptureWorkerTestFaults::default());
    }
    let first_pcm_delay = match first_pcm_delay_ms.map(str::trim) {
        None | Some("") => None,
        Some(text) => Some(Duration::from_millis(text.parse::<u64>().map_err(
            |_| {
                format!(
                    "{TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_ENV} must be a whole number of milliseconds, got {text:?}"
                )
            },
        )?)),
    };
    Ok(CaptureWorkerTestFaults {
        first_pcm_delay,
        fail: fail.map(str::trim) == Some("1"),
    })
}

fn capture_worker_test_faults_from_env() -> Result<CaptureWorkerTestFaults, String> {
    let smoke_rpc = std::env::var("VIDEORC_ENABLE_SMOKE_RPC").ok();
    let first_pcm_delay_ms = std::env::var(TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_ENV).ok();
    let fail = std::env::var(TEST_CAPTURE_WORKER_FAIL_ENV).ok();
    if smoke_rpc.as_deref() != Some("1") && (first_pcm_delay_ms.is_some() || fail.is_some()) {
        tracing::warn!(
            "{TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_ENV} / {TEST_CAPTURE_WORKER_FAIL_ENV} are set without VIDEORC_ENABLE_SMOKE_RPC=1 and ignored"
        );
    }
    capture_worker_test_faults(
        smoke_rpc.as_deref(),
        first_pcm_delay_ms.as_deref(),
        fail.as_deref(),
    )
}

/// How a microphone proves itself after opening. `None` at the call site
/// means no readiness wait at all (the warm standby, a system source).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadinessPolicy {
    /// The owner thread's deadline for the first fresh frame. The caller's
    /// outer wait gets this plus a margin, so the owner's reason (with its
    /// evidence) wins over a bare timeout.
    budget: Duration,
    /// Test-only: frames before `open + this` are discarded (counted as
    /// withheld), so readiness sees its first fresh frame then.
    withhold_first_pcm: Option<Duration>,
    /// Test-only: fail readiness at once with this reason.
    fail_with: Option<&'static str>,
}

impl ReadinessPolicy {
    const fn standard() -> Self {
        Self {
            budget: MICROPHONE_READINESS_BUDGET,
            withhold_first_pcm: None,
            fail_with: None,
        }
    }

    fn for_worker(device_id: &str, faults: CaptureWorkerTestFaults) -> Self {
        Self {
            budget: microphone_readiness_budget(device_id),
            withhold_first_pcm: faults.first_pcm_delay,
            fail_with: faults.fail.then_some(INJECTED_WORKER_READINESS_FAILURE),
        }
    }
}

/// Margin the caller's outer readiness wait adds past the owner thread's
/// deadline: the owner must have had its chance to report what it saw.
const READINESS_OUTER_MARGIN: Duration = Duration::from_millis(500);

/// `10s`, `2s`, `2.5s`: the budget as the readiness sentences print it.
fn readiness_budget_label(budget: Duration) -> String {
    let seconds = budget.as_secs_f64();
    if seconds.fract() == 0.0 {
        format!("{}s", seconds as u64)
    } else {
        format!("{seconds}s")
    }
}

/// How the readiness wait judged one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadinessVerdict {
    Fresh,
    Stale,
    FutureDated,
    Malformed,
    /// Discarded by the test-only first-PCM delay.
    Withheld,
}

/// What the readiness wait saw (plan 195 S1), so the failure reason in a
/// support bundle separates a microphone that never delivered from one whose
/// frames the bus could not accept: too old, stamped in the future, or the
/// wrong shape.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ReadinessEvidence {
    received: u64,
    stale: u64,
    future_dated: u64,
    malformed: u64,
    withheld: u64,
    /// When the first frame of any kind arrived, after the open returned.
    first_arrival: Option<Duration>,
    /// Age of the youngest stale frame when it was judged.
    newest_stale_age: Option<Duration>,
    /// How far ahead of the clock the furthest future-dated frame was.
    furthest_ahead: Option<Duration>,
    largest_frame: Option<Duration>,
}

impl ReadinessEvidence {
    fn judge(
        &mut self,
        frame: &AudioFrame,
        now: Instant,
        since: Instant,
        withheld: bool,
    ) -> ReadinessVerdict {
        self.received += 1;
        self.first_arrival
            .get_or_insert_with(|| now.saturating_duration_since(since));
        let duration = frame_duration(frame);
        self.largest_frame = Some(
            self.largest_frame
                .map_or(duration, |largest| largest.max(duration)),
        );
        if withheld {
            self.withheld += 1;
            return ReadinessVerdict::Withheld;
        }
        if !valid_frame_shape(frame) {
            self.malformed += 1;
            return ReadinessVerdict::Malformed;
        }
        if frame.captured_at > now {
            self.future_dated += 1;
            let ahead = frame.captured_at.duration_since(now);
            self.furthest_ahead = Some(
                self.furthest_ahead
                    .map_or(ahead, |furthest| furthest.max(ahead)),
            );
            return ReadinessVerdict::FutureDated;
        }
        let age = now.duration_since(frame.captured_at);
        if age > MAX_FRAME_AGE {
            self.stale += 1;
            self.newest_stale_age =
                Some(self.newest_stale_age.map_or(age, |newest| newest.min(age)));
            return ReadinessVerdict::Stale;
        }
        ReadinessVerdict::Fresh
    }

    /// `0 frames received`, or `9 frames received, all stale (newest 480 ms
    /// old), largest packet 500 ms, first after 1210 ms`.
    fn summary(&self) -> String {
        if self.received == 0 {
            return "0 frames received".to_string();
        }
        let ms = |duration: Duration| duration.as_millis();
        let count = |n: u64| {
            if n == self.received {
                "all".to_string()
            } else {
                n.to_string()
            }
        };
        let mut parts = vec![format!("{} frames received", self.received)];
        if self.stale > 0 {
            parts.push(format!(
                "{} stale (newest {} ms old)",
                count(self.stale),
                self.newest_stale_age.map_or(0, ms)
            ));
        }
        if self.future_dated > 0 {
            parts.push(format!(
                "{} future-dated (up to {} ms ahead)",
                count(self.future_dated),
                self.furthest_ahead.map_or(0, ms)
            ));
        }
        if self.malformed > 0 {
            parts.push(format!("{} malformed", count(self.malformed)));
        }
        if self.withheld > 0 {
            parts.push(format!(
                "{} withheld by {TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_ENV}",
                count(self.withheld)
            ));
        }
        if let Some(largest) = self.largest_frame {
            parts.push(format!("largest packet {} ms", ms(largest)));
        }
        if let Some(first) = self.first_arrival {
            parts.push(format!("first after {} ms", ms(first)));
        }
        parts.join(", ")
    }
}

fn frame_duration(frame: &AudioFrame) -> Duration {
    let frames = frame.samples.len() / usize::from(frame.channels.max(1));
    Duration::from_secs_f64(frames as f64 / f64::from(frame.sample_rate.max(1)))
}

/// Counts the readiness wait never reached the bus: the capture worker
/// accepts and drops packets before they leave the adapter (plan 195 S1).
fn worker_stats_summary(stats: &AudioCaptureStats) -> Option<String> {
    let (captured, dropped) = (stats.captured_frames(), stats.dropped_frames());
    (captured > 0 || dropped > 0)
        .then(|| format!("capture worker passed {captured} and dropped {dropped} PCM frames"))
}

/// The readiness failure a support bundle can answer from: the first sentence
/// with the budget, then what arrived, the worker's own counts, and its last
/// stderr lines when it has any.
fn readiness_failure_reason(
    source: &ProducerSource,
    budget: Duration,
    evidence: &ReadinessEvidence,
    stopped: bool,
) -> String {
    let first = if stopped {
        "The microphone stopped before readiness".to_string()
    } else {
        format!(
            "The microphone did not deliver fresh PCM within {}",
            readiness_budget_label(budget)
        )
    };
    let mut detail = vec![evidence.summary()];
    detail.extend(worker_stats_summary(&source.stats));
    let fallback = format!("{first}: {}.", detail.join("; "));
    let mut reason = source.failure_reason(&fallback);
    if reason != fallback {
        // The platform's own failure (the worker died, the stream stopped)
        // leads; the readiness counts still follow it.
        reason = format!("{reason} ({})", detail.join("; "));
    }
    if let Some(tail) = source.worker_stderr_tail() {
        reason = format!("{reason} Worker stderr: {tail}");
    }
    reason
}

async fn prepare_producer_with(
    open: impl FnOnce() -> anyhow::Result<ProducerSource> + Send + 'static,
    operation_cancelled: Arc<AtomicBool>,
    count: Arc<AtomicU64>,
    spawn: impl FnOnce(OwnerTask) -> io::Result<thread::JoinHandle<()>>,
    phase: impl Fn(OwnerPhase) + Send + 'static,
    require_readiness: bool,
) -> anyhow::Result<ManagedProducer> {
    prepare_producer_in(
        SourceRole::Microphone,
        open,
        operation_cancelled,
        count,
        spawn,
        phase,
        require_readiness.then_some(ReadinessPolicy::standard()),
    )
    .await
}

async fn prepare_producer_in(
    role: SourceRole,
    open: impl FnOnce() -> anyhow::Result<ProducerSource> + Send + 'static,
    operation_cancelled: Arc<AtomicBool>,
    count: Arc<AtomicU64>,
    spawn: impl FnOnce(OwnerTask) -> io::Result<thread::JoinHandle<()>>,
    phase: impl Fn(OwnerPhase) + Send + 'static,
    readiness: Option<ReadinessPolicy>,
) -> anyhow::Result<ManagedProducer> {
    let permit = ProducerPermit::acquire_role(role, count)?;
    let mut cancellation = OpenCancellation(Some(Arc::new(AtomicBool::new(false))));
    let worker_cancelled = cancellation.0.as_ref().expect("armed cancellation").clone();
    let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (completion_guard, completion) = completion_channel();
    let mut closed = completion.state.clone();
    // Shared with the outer wait, so a timeout there still reports the counts.
    let evidence: Arc<std::sync::Mutex<ReadinessEvidence>> = Arc::default();
    let owner_evidence = evidence.clone();
    spawn(Box::new(move || {
        let _completion = completion_guard;
        let _permit = permit;
        let cancelled = || {
            worker_cancelled.load(Ordering::Acquire) || operation_cancelled.load(Ordering::Acquire)
        };
        if cancelled() {
            return;
        }
        let source = match open() {
            Ok(source) => source,
            Err(error) => {
                let _ = opened_tx.send(Err(error));
                return;
            }
        };
        phase(OwnerPhase::BeforeOpened);
        if cancelled() || opened_tx.send(Ok(())).is_err() {
            return;
        }
        if let Some(policy) = readiness {
            let opened_at = Instant::now();
            let deadline = opened_at + policy.budget;
            let withhold_until = policy.withhold_first_pcm.map(|delay| opened_at + delay);
            if let Some(reason) = policy.fail_with {
                let _ = ready_tx.send(Err(anyhow::anyhow!(reason)));
                return;
            }
            loop {
                if cancelled() {
                    return;
                }
                if Instant::now() >= deadline {
                    let evidence = owner_evidence.lock().unwrap_or_else(|p| p.into_inner());
                    let _ = ready_tx.send(Err(anyhow::anyhow!(readiness_failure_reason(
                        &source,
                        policy.budget,
                        &evidence,
                        false
                    ))));
                    return;
                }
                match source.receiver.recv_timeout(Duration::from_millis(20)) {
                    Ok(frame) => {
                        let now = Instant::now();
                        let withheld = withhold_until.is_some_and(|until| now < until);
                        let verdict = owner_evidence
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .judge(&frame, now, opened_at, withheld);
                        if verdict == ReadinessVerdict::Fresh {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let evidence = owner_evidence.lock().unwrap_or_else(|p| p.into_inner());
                        let _ = ready_tx.send(Err(anyhow::anyhow!(readiness_failure_reason(
                            &source,
                            policy.budget,
                            &evidence,
                            true
                        ))));
                        return;
                    }
                }
            }
        }
        let (stop_tx, stop_rx) = mpsc::channel();
        let (producer, owner) = source.into_managed(stop_tx, completion);
        phase(OwnerPhase::BeforeReady);
        if cancelled() || ready_tx.send(Ok(producer)).is_err() {
            return;
        }
        let _ = stop_rx.recv();
        drop(owner);
    }))?;
    let result: anyhow::Result<ManagedProducer> = async {
        tokio::time::timeout(role.open_budget(), opened_rx)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "{} opening exceeded {}s; its owner is still responsible for cleanup.",
                    role.label(),
                    role.open_budget().as_secs()
                )
            })???;
        let budget = readiness.map_or(MICROPHONE_READINESS_BUDGET, |policy| policy.budget);
        let producer = tokio::time::timeout(budget + READINESS_OUTER_MARGIN, ready_rx)
            .await
            .map_err(|_| {
                let evidence = evidence.lock().unwrap_or_else(|p| p.into_inner());
                anyhow::anyhow!(
                    "Microphone readiness exceeded {}: {}.",
                    readiness_budget_label(budget),
                    evidence.summary()
                )
            })???;
        Ok(producer)
    }
    .await;
    let producer = match result {
        Ok(producer) => producer,
        Err(error) => {
            cancellation
                .0
                .as_ref()
                .expect("armed cancellation")
                .store(true, Ordering::Release);
            // A failed readiness response precedes driver Drop. Do not let a
            // sequential restore race that still-owned capture lease.
            let cleanup = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let state = *closed.borrow();
                    match state {
                        ProducerCompletion::Closed => return true,
                        ProducerCompletion::Panicked => return false,
                        ProducerCompletion::Running => {}
                    }
                    if closed.changed().await.is_err() {
                        return false;
                    }
                }
            })
            .await;
            return if cleanup == Ok(true) {
                Err(error)
            } else {
                Err(PreparationCleanupPending(error.to_string()).into())
            };
        }
    };
    cancellation.disarm();
    Ok(producer)
}

struct ProducerLifetime {
    owner: Option<Box<dyn Send>>,
    permit: Option<ProducerPermit>,
    completion: Option<CompletionGuard>,
}
impl Drop for ProducerLifetime {
    fn drop(&mut self) {
        // Driver teardown precedes capacity release and completion, including
        // failure to spawn the dedicated owner thread.
        drop(self.owner.take());
        drop(self.permit.take());
        drop(self.completion.take());
    }
}
fn own_initial_source(
    source: NativeAudioSource,
    count: Arc<AtomicU64>,
) -> anyhow::Result<ManagedProducer> {
    let permit = ProducerPermit::acquire(count)?;
    adopt_initial_source(source, permit)
}
fn adopt_initial_source(
    source: NativeAudioSource,
    permit: ProducerPermit,
) -> anyhow::Result<ManagedProducer> {
    let (stop_tx, stop_rx) = mpsc::channel();
    let (completion_guard, completion) = completion_channel();
    let (producer, owner) = ProducerSource::native(source).into_managed(stop_tx, completion);
    let lifetime = ProducerLifetime {
        owner: Some(owner),
        permit: Some(permit),
        completion: Some(completion_guard),
    };
    spawn_owner(Box::new(move || {
        let _ = stop_rx.recv();
        drop(lifetime);
    }))?;
    Ok(producer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCommitReceipt {
    pub session_id: String,
    pub request_id: String,
    pub generation: u64,
    pub cutover_sample: u64,
    pub device_id: Option<String>,
    pub output_observed: bool,
}

/// Why a mixed input left the session. A source whose buffers kept arriving
/// but could not be placed on the timeline did not stop; saying it did sends
/// the user to check a working device (plan 070).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceLossReason {
    /// EOF, a callback stall, or a platform-reported capture failure.
    CaptureStopped,
    /// Buffers arrived, but none could be placed for the loss deadline.
    TimelineRejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLoss {
    pub reason: SourceLossReason,
    pub generation: u64,
    pub device_name: String,
    pub after_ms: u64,
    /// What ended the capture, as it recorded it (a capture worker's stop
    /// cause, with the device redacted), for the log; never shown as health
    /// copy.
    pub detail: Option<String>,
}

/// A timeline loss that ended (plan 076): the source, which never stopped
/// delivering, placed audio again. A placement loss never retires a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRecovery {
    pub generation: u64,
    pub device_name: String,
    /// Recording-window time of the recovery.
    pub after_ms: u64,
    /// From the source's last placed audio before the loss to its first after.
    pub gap_ms: u64,
}

/// The output fell behind the wall clock and captured audio was replaced with
/// silence (plan 076): the FIFO reader stopped draining, the sources did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputStallReport {
    pub duration_ms: u64,
    pub max_lag_ms: u64,
    /// Captured audio (microphone and system) replaced with silence, plus
    /// the silence written because a source delivered nothing for time the
    /// bus itself did not run. That time alone (`unwatched_ms`) is no loss:
    /// what a source queued meanwhile is still written.
    pub lost_ms: u64,
    /// When the output caught up again (issue #3214: what covered the stall
    /// is read from the window that ends here).
    pub ended_at: Instant,
    /// How long PCM writes waited on the reader since the output last kept
    /// pace, all together. Far shorter than the episode means the bus thread
    /// itself ran late, not FFmpeg.
    pub write_wait_ms: u64,
    /// Issue #3214: how long the bus did not run at all during the episode
    /// (this computer paused or starved the whole backend).
    pub unwatched_ms: u64,
}
impl OutputStallReport {
    /// The reader did not stop; the bus did not run (issue #3214).
    pub fn mostly_unwatched(&self) -> bool {
        self.unwatched_ms * 2 >= self.duration_ms
    }
}

/// Issue 1064: what the microphone silence watchdog reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneSilenceChange {
    /// The selected, unmuted, live microphone captured nothing but digital
    /// silence for the watchdog's hold.
    Silent,
    /// Sound came back after such a run.
    Recovered,
}

/// Issue 1064: a microphone that delivers frames holding no sound at all (a
/// Windows DirectShow device returning 1-LSB silence while the renderer's own
/// analyser heard the room). The loss flow never sees it: frames arrive and
/// the timeline places them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneSilenceEvent {
    pub change: MicrophoneSilenceChange,
    pub generation: u64,
    pub device_name: String,
    /// Recording-window time of the change.
    pub after_ms: u64,
    /// How long the captured microphone had been silent: the hold when it is
    /// reported, the whole run once sound returns.
    pub silent_ms: u64,
}

/// Noise reduction refused or failed a microphone frame (non-finite or past
/// its headroom, or a non-finite model output). The bus wrote exact zeros for
/// the microphone over that stretch instead of untreated audio, and nothing
/// else on the bus noticed: system audio, sounds and the live controls went
/// on. One event per episode; an episode ends after
/// [`MICROPHONE_DENOISE_EPISODE_RECOVERY`] of clean processing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneDenoiseSilencedEvent {
    pub generation: u64,
    pub device_name: String,
    /// Recording-window time of the first silenced chunk.
    pub after_ms: u64,
    /// The processor's refusal, for the log.
    pub reason: &'static str,
}

/// How long noise reduction must process clean input after a refusal before
/// the next refusal is a new episode, so a driver that keeps sending bad
/// frames raises one event, not one per chunk.
pub(crate) const MICROPHONE_DENOISE_EPISODE_RECOVERY: Duration = Duration::from_secs(1);

/// Issue 1064: captured microphone samples under this peak are digital
/// silence (-80 dBFS: three 16-bit steps); a 1-LSB DirectShow device sits
/// 10 dB under it. Most rooms sit far above it, but not every microphone: a
/// Logitech C920 holds a quiet room at one or two steps through every path.
/// On Windows the watchdog suppresses a report while WASAPI also hears a
/// quiet floor (`microphone_reference`), but only once this microphone has
/// carried real sound in the session ([`MICROPHONE_HEARD_SOUND`]).
pub(crate) const MICROPHONE_SILENCE_FLOOR: f32 = 1.0e-4;
/// How long the captured microphone stays under the floor before it is
/// reported, and how long sound must stay above it before the report ends.
pub(crate) const MICROPHONE_SILENCE_HOLD: Duration = Duration::from_secs(3);
const MICROPHONE_SILENCE_RECOVERY_HOLD: Duration = Duration::from_millis(500);
/// Q229 (owner: "mitigate"): how much real sound (captured frames above the
/// floor, in eligible chunks, not necessarily in one run) a microphone must
/// carry in this session before a quiet WASAPI reference may hide the silence
/// report. Before that, faint hiss still warns, so a microphone muted at the
/// source or turned to 0 % from the start is caught; true zeros always warn.
const MICROPHONE_HEARD_SOUND: Duration = MICROPHONE_SILENCE_RECOVERY_HOLD;

fn hold_frames(hold: Duration) -> u64 {
    (hold.as_secs_f64() * f64::from(NATIVE_AUDIO_SAMPLE_RATE)).round() as u64
}

/// A silence verdict for one chunk of captured microphone PCM, with the length
/// of the silent run it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MicrophoneSilenceVerdict {
    Silent { silent_ms: u64 },
    Recovered { silent_ms: u64 },
}

impl MicrophoneSilenceVerdict {
    fn change(self) -> MicrophoneSilenceChange {
        match self {
            Self::Silent { .. } => MicrophoneSilenceChange::Silent,
            Self::Recovered { .. } => MicrophoneSilenceChange::Recovered,
        }
    }

    fn silent_ms(self) -> u64 {
        match self {
            Self::Silent { silent_ms } | Self::Recovered { silent_ms } => silent_ms,
        }
    }
}

/// Issue 1064: the microphone silence watchdog, across chunks. It counts
/// captured frames only (timeline fill is the loss flow's), and only while the
/// chunk is eligible: a microphone selected, not muted by the user, its input
/// live, the bus not draining. Ineligible chunks reset the counting without
/// changing the report, so a mute never raises it and never ends it.
#[derive(Debug, Default)]
pub(crate) struct MicrophoneSilenceWatchdog {
    /// Captured frames under the floor in the current run.
    silent_frames: u64,
    /// Bus position of the first chunk of that run.
    silent_start_frame: u64,
    /// Captured frames above the floor since the run, while reported silent.
    sounding_frames: u64,
    silent: bool,
    /// The capture generation being judged (a switch is a new generation).
    microphone: Option<u64>,
    /// Captured frames above the floor that microphone has delivered in
    /// eligible chunks this session ([`MICROPHONE_HEARD_SOUND`]).
    heard_frames: u64,
}

impl MicrophoneSilenceWatchdog {
    pub(crate) fn is_silent(&self) -> bool {
        self.silent
    }

    /// The microphone now captured, by its generation (`None`: none or the
    /// bus is draining). A different one has carried no sound yet; a mute
    /// keeps the generation, so it keeps what was heard.
    pub(crate) fn select_microphone(&mut self, generation: Option<u64>) {
        if self.microphone != generation {
            self.microphone = generation;
            self.heard_frames = 0;
        }
    }

    /// Whether this microphone has carried real sound in this session.
    pub(crate) fn heard_sound(&self) -> bool {
        self.heard_frames >= hold_frames(MICROPHONE_HEARD_SOUND)
    }

    /// The current run of silence, in milliseconds.
    pub(crate) fn silent_ms(&self) -> u64 {
        self.silent_frames * 1_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE)
    }

    /// One chunk: `peak` is its loudest captured sample and `captured_frames`
    /// how many frames the device really delivered. `reference` is asked,
    /// only when a run has held long enough to report, what WASAPI heard of
    /// the same microphone since the run's first chunk on the bus timeline.
    pub(crate) fn observe(
        &mut self,
        peak: f32,
        captured_frames: u64,
        eligible: bool,
        chunk_start_frame: u64,
        reference: impl FnOnce(u64) -> ReferenceHearing,
    ) -> Option<MicrophoneSilenceVerdict> {
        if !eligible || captured_frames == 0 {
            self.silent_frames = 0;
            self.sounding_frames = 0;
            return None;
        }
        if peak >= MICROPHONE_SILENCE_FLOOR {
            self.heard_frames = self.heard_frames.saturating_add(captured_frames);
        }
        if peak < MICROPHONE_SILENCE_FLOOR {
            if self.silent_frames == 0 {
                self.silent_start_frame = chunk_start_frame;
            }
            self.sounding_frames = 0;
            self.silent_frames += captured_frames;
            if !self.silent && self.silent_frames >= hold_frames(MICROPHONE_SILENCE_HOLD) {
                // WASAPI heard nothing either: a quiet room, not a silent
                // microphone, but only for a microphone that has already
                // carried real sound this session (Q229); before that, faint
                // hiss may be a microphone muted at the source. The run keeps
                // counting and asks again with the next chunk, so sound the
                // recording misses still raises it.
                if self.heard_sound()
                    && reference(self.silent_start_frame) == ReferenceHearing::Quiet
                {
                    return None;
                }
                self.silent = true;
                return Some(MicrophoneSilenceVerdict::Silent {
                    silent_ms: self.silent_ms(),
                });
            }
            return None;
        }
        if !self.silent {
            self.silent_frames = 0;
            return None;
        }
        // A click in a silent run is not sound coming back: the run keeps its
        // length until sound has held for the recovery hold.
        self.sounding_frames += captured_frames;
        if self.sounding_frames >= hold_frames(MICROPHONE_SILENCE_RECOVERY_HOLD) {
            let silent_ms = self.silent_ms();
            self.silent = false;
            self.silent_frames = 0;
            self.sounding_frames = 0;
            return Some(MicrophoneSilenceVerdict::Recovered { silent_ms });
        }
        None
    }
}

/// The loudest captured sample of a rendered chunk and how many of its frames
/// the device delivered (the rest is timeline fill).
fn captured_peak(raw: &RenderedPcm) -> (f32, u64) {
    let mut peak = 0.0_f32;
    let mut captured = 0_u64;
    for (frame, samples) in raw.captured.iter().zip(raw.samples.chunks_exact(2)) {
        if *frame {
            captured += 1;
            for sample in samples {
                peak = peak.max(sample.abs());
            }
        }
    }
    (peak, captured)
}

#[derive(Debug)]
pub struct AudioObservation {
    pub generation: u64,
    pub device_name: String,
    pub selected_input: bool,
    pub captured_frames: u64,
    pub dropped_frames: u64,
    pub live_peak: f32,
    #[cfg(test)]
    pub session_peak: f32,
    /// Raw microphone peak for capture health, before any bus processing.
    pub capture_session_peak: f32,
    /// Valid source frames received, independent of output placement.
    pub received_capture_frames: u64,
    pub elapsed_secs: Option<f64>,
    pub input_state: NativeAudioInputState,
    pub source_loss_after_ms: Option<u64>,
    pub losses: Vec<SourceLoss>,
    pub recoveries: Vec<SourceRecovery>,
    pub output_stalls: Vec<OutputStallReport>,
    /// W162: how much of the take's sound a slow computer has cost so far, in
    /// milliseconds, when it is time to say so ([`MissingSound`]).
    pub sound_missing_ms: Option<u64>,
    /// Issue 1064: the silence watchdog's changes since the last observation.
    pub silence_events: Vec<MicrophoneSilenceEvent>,
    /// Noise reduction episodes that silenced the microphone since the last
    /// observation (one per episode).
    pub denoise_events: Vec<MicrophoneDenoiseSilencedEvent>,
}

/// Test-only view of every frame the bus offers the caption tap.
#[cfg(test)]
type CaptionObserver = Arc<dyn Fn(&AudioFrame) + Send + Sync>;

/// Plan 092 Phase C: one chunk's contribution to a level meter.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ChunkLevels {
    peak: f32,
    sum_squares: f64,
    samples: u64,
}

impl ChunkLevels {
    fn of(samples: &[f32]) -> Self {
        let mut peak = 0.0_f32;
        let mut sum_squares = 0.0_f64;
        for sample in samples {
            peak = peak.max(sample.abs());
            sum_squares += f64::from(*sample) * f64::from(*sample);
        }
        Self {
            peak,
            sum_squares,
            samples: samples.len() as u64,
        }
    }
}

/// Plan 092 Phase C: a level meter's window, filled every chunk by the bus and
/// drained by the `audio.levels` sampler: the loudest sample and the sum of
/// squares since the last read.
#[derive(Debug, Clone, Copy, Default)]
struct LevelWindow {
    peak: f32,
    sum_squares: f64,
    samples: u64,
}

impl LevelWindow {
    fn add(&mut self, chunk: ChunkLevels) {
        self.peak = self.peak.max(chunk.peak);
        self.sum_squares += chunk.sum_squares;
        self.samples += chunk.samples;
    }

    /// The reading since the last take, and an empty window; None without samples.
    fn take(&mut self) -> Option<crate::protocol::AudioLevelReading> {
        let window = std::mem::take(self);
        (window.samples > 0).then(|| {
            crate::protocol::AudioLevelReading::from_window(
                window.peak,
                window.sum_squares / window.samples as f64,
            )
        })
    }
}

#[derive(Debug, Default)]
struct BusLevelWindows {
    microphone: LevelWindow,
    system: LevelWindow,
    sounds: LevelWindow,
    master: LevelWindow,
    master_clipped_samples: u64,
}

/// Plan 092 Phase C: the bus's level readings since the previous take.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BusLevels {
    /// The processed microphone (gain and mute applied), before any sum.
    pub microphone: Option<crate::protocol::AudioLevelReading>,
    /// The gained system-audio contribution, while it is mixed.
    pub system_audio: Option<crate::protocol::AudioLevelReading>,
    /// Plan 189: the soundboard's contribution (after every gain), while a
    /// sound plays.
    pub sounds: Option<crate::protocol::AudioLevelReading>,
    /// The chunk as written: what the recording and the stream get.
    pub master: Option<crate::protocol::AudioLevelReading>,
    pub master_clipped_samples: u64,
    /// Issue 1064: the silence watchdog's current report, so the meter's
    /// status word and its level come from the same reading.
    pub microphone_silent: bool,
}

impl BusLevels {
    pub fn is_empty(&self) -> bool {
        self.microphone.is_none()
            && self.system_audio.is_none()
            && self.sounds.is_none()
            && self.master.is_none()
    }
}

/// A cancellation test's probe: the timeline generation the ramp must keep,
/// and how to prepare that timeline's input.
#[cfg(test)]
type CancellationInput = (u64, fn(&mut AudioTimeline));

struct AudioShared {
    owner_present: bool,
    retiring: Vec<(String, tokio::sync::watch::Receiver<ProducerCompletion>)>,
    status: AudioBusStatus,
    stats: Arc<AudioCaptureStats>,
    totals: Arc<AudioCaptureStats>,
    ever_selected: bool,
    last_selected_name: String,
    losses: VecDeque<SourceLoss>,
    recoveries: VecDeque<SourceRecovery>,
    output_stalls: VecDeque<OutputStallReport>,
    missing_sound: MissingSound,
    /// Issue 1064: the silence watchdog's changes, drained by the sampler.
    silence_events: VecDeque<MicrophoneSilenceEvent>,
    /// Issue 1064: the watchdog's current report, read with the levels.
    microphone_silent: bool,
    /// Noise reduction episodes not yet observed, drained by the sampler and
    /// claimed by the finalizer after the bus has joined.
    denoise_events: VecDeque<MicrophoneDenoiseSilencedEvent>,
    system: SystemShared,
    system_stats: Arc<AudioCaptureStats>,
    mix_clipped_samples: u64,
    levels: BusLevelWindows,
    /// Plan 157: per-source PCM taps (microphone → Camera file, system →
    /// Screen file). `None` on every session without separate recordings.
    source_taps: Option<Arc<crate::source_audio_tap::SourceAudioTaps>>,
    /// The bus has offered its last sample.
    sound_ended: bool,
    /// #1068: where the microphone goes when this bus ends, instead of
    /// closing. Set by [`SessionAudio::offer_microphone_handover`].
    microphone_handover: Option<HandoverOffer>,
    /// The bus handed its microphone to [`MicrophoneHandover`]; the writer
    /// then does not wait for that producer to close.
    microphone_carried: bool,
    #[cfg(test)]
    caption_observer: Option<CaptionObserver>,
    #[cfg(test)]
    after_ramp: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    #[cfg(test)]
    cancellation_input: Option<CancellationInput>,
    #[cfg(test)]
    mix_observation: Option<Arc<std::sync::Mutex<MixTestObservation>>>,
    #[cfg(test)]
    mix_fixture_gate: Option<Arc<MixFixtureGate>>,
    /// Issue #3214: once the cursor reaches `.0`, the bus thread sleeps for
    /// `.1`, as if this computer had paused the whole backend.
    #[cfg(test)]
    bus_pause_fixture: Option<(u64, Duration)>,
    #[cfg(debug_assertions)]
    caption_injector: Option<crate::audio::CaptionContractTestAudioInjector>,
}

#[derive(Clone)]
pub struct AudioSwitchHandle {
    commands: mpsc::SyncSender<AudioSwitchCommand>,
    shared: Arc<std::sync::Mutex<AudioShared>>,
    producer_count: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    /// When `request_stop` was first called; the bus drains up to it.
    stop_requested_at: Arc<OnceLock<Instant>>,
    /// How long a microphone handoff may take from admission to commit on
    /// this bus ([`handoff_budget`]).
    handoff_budget: Duration,
    /// Set once by [`SessionAudio::request_silent_drain`]; irreversible.
    draining: Arc<AtomicBool>,
}

/// A microphone hot-swap's budget from admission to commit with no bus delay.
const HANDOFF_BASE_BUDGET: Duration = Duration::from_secs(1);

/// How long a microphone handoff may take from admission to commit (PR #477
/// review). A positive microphone offset is a bus delay D (plan 069 decision
/// 8): the candidate's first sample lands D after it was captured, and the
/// cursor reaches it one playout delay after that. So a candidate can cover
/// the cutover only after admission + D + playout. Every deadline on the
/// handoff (the bus's own and the caller's receipt wait) extends by both, or
/// an offset near +850 ms would cancel every hot-swap.
fn handoff_budget(microphone_delay_frames: u64, playout_delay: Duration) -> Duration {
    HANDOFF_BASE_BUDGET
        + Duration::from_nanos(
            microphone_delay_frames.saturating_mul(1_000_000_000)
                / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
        )
        + playout_delay
}

/// The reference follows microphone ownership even while watchdog sampling
/// is ineligible. A muted microphone keeps its reader only for the same
/// capture generation; a failed start is attempted once per generation.
fn sync_microphone_reference<T>(
    reference: &mut Option<(u64, Option<T>)>,
    active_generation: Option<u64>,
    eligible: bool,
    start: impl FnOnce() -> Option<T>,
) {
    if reference
        .as_ref()
        .is_some_and(|(generation, _)| Some(*generation) != active_generation)
    {
        *reference = None;
    }
    if reference.is_none()
        && eligible
        && let Some(generation) = active_generation
    {
        *reference = Some((generation, start()));
    }
}

enum HandoffPurpose {
    Commit,
    Release {
        closed: tokio::sync::oneshot::Sender<Vec<tokio::sync::watch::Receiver<ProducerCompletion>>>,
    },
    Restore {
        failure: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplacementDisposition {
    Concurrent,
    KnownSelfOwnedExclusive,
}

fn replacement_disposition(shared: &AudioShared, target: Option<&str>) -> ReplacementDisposition {
    if target.is_some()
        && ((shared.owner_present
            && shared.status.device_id.as_deref() == target
            && shared.stats.input_state() != NativeAudioInputState::Live)
            || shared.retiring.iter().any(|(id, completion)| {
                Some(id.as_str()) == target && *completion.borrow() != ProducerCompletion::Closed
            }))
    {
        ReplacementDisposition::KnownSelfOwnedExclusive
    } else {
        ReplacementDisposition::Concurrent
    }
}

struct AudioSwitchCommand {
    purpose: HandoffPurpose,
    request: crate::live_source_switch::SourceSwitchParams,
    coordinator: Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
    cancelled: Arc<AtomicBool>,
    candidate: Option<ManagedProducer>,
    admitted_at: Instant,
    acknowledgement: tokio::sync::oneshot::Sender<anyhow::Result<AudioCommitReceipt>>,
}

pub struct InitialAudioSource {
    source: InitialInput,
}
impl std::fmt::Debug for InitialAudioSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InitialAudioSource")
            .field("device_id", &self.device_id())
            .field("device_name", &self.device_name())
            .finish_non_exhaustive()
    }
}
enum InitialInput {
    /// A bare CoreAudio source adopted at attach. Only tests build one since
    /// S4 moved every session onto `attach_prepared_with`; production hands
    /// over `Owned` producers (including the warm standby).
    #[cfg_attr(not(test), allow(dead_code))]
    Warm(NativeAudioSource),
    Owned {
        producer: ManagedProducer,
        count: Arc<AtomicU64>,
    },
}
impl InitialAudioSource {
    #[cfg(test)]
    pub fn warm(source: NativeAudioSource) -> Self {
        Self {
            source: InitialInput::Warm(source),
        }
    }
    /// The microphone's frames as they are captured, once. It stays open while
    /// `self` does.
    pub(crate) fn take_frames(&mut self) -> Option<mpsc::Receiver<AudioFrame>> {
        match &mut self.source {
            InitialInput::Warm(source) => source.receiver.take(),
            InitialInput::Owned { producer, .. } => producer.receiver.take(),
        }
    }
    pub fn owned_producer_count(&self) -> u64 {
        match &self.source {
            InitialInput::Owned { .. } => 1,
            InitialInput::Warm(_) => 0,
        }
    }
    pub fn stats_handle(&self) -> Arc<AudioCaptureStats> {
        match &self.source {
            InitialInput::Warm(source) => source.stats_handle(),
            InitialInput::Owned { producer, .. } => producer.stats.clone(),
        }
    }
    pub fn device_name(&self) -> String {
        match &self.source {
            InitialInput::Warm(source) => source.device_name.clone(),
            InitialInput::Owned { producer, .. } => producer.device_name.clone(),
        }
    }
    fn device_id(&self) -> String {
        match &self.source {
            InitialInput::Warm(source) => format!("microphone:coreaudio:{}", source.device_id),
            InitialInput::Owned { producer, .. } => producer.device_id.clone(),
        }
    }
    #[cfg(debug_assertions)]
    fn caption_injector(&self) -> Option<crate::audio::CaptionContractTestAudioInjector> {
        match &self.source {
            InitialInput::Warm(source) => source.caption_contract_test_injector.clone(),
            InitialInput::Owned { producer, .. } => producer.caption_injector.clone(),
        }
    }
    fn count(&self) -> Arc<AtomicU64> {
        match &self.source {
            InitialInput::Warm(_) => Arc::new(AtomicU64::new(0)),
            InitialInput::Owned { count, .. } => count.clone(),
        }
    }
    fn into_owned(self, count: Arc<AtomicU64>) -> anyhow::Result<ManagedProducer> {
        match self.source {
            InitialInput::Warm(source) => own_initial_source(source, count),
            InitialInput::Owned { producer, .. } => Ok(producer),
        }
    }
}

pub async fn prepare_initial_native(device_id: u32) -> anyhow::Result<InitialAudioSource> {
    let count = Arc::new(AtomicU64::new(0));
    let producer = prepare_native_with_readiness(
        device_id,
        Arc::new(AtomicBool::new(false)),
        count.clone(),
        false,
    )
    .await?;
    Ok(InitialAudioSource {
        source: InitialInput::Owned { producer, count },
    })
}

async fn prepare_adapter(
    device_id: String,
    ffmpeg_path: String,
    cancelled: Arc<AtomicBool>,
    count: Arc<AtomicU64>,
) -> anyhow::Result<ManagedProducer> {
    let faults = capture_worker_test_faults_from_env().map_err(anyhow::Error::msg)?;
    let policy = ReadinessPolicy::for_worker(&device_id, faults);
    prepare_producer_in(
        SourceRole::Microphone,
        move || {
            crate::audio_capture_adapter::open(&ffmpeg_path, &device_id)
                .map(|source| ProducerSource::worker(device_id, source))
        },
        cancelled,
        count,
        spawn_owner,
        |_| {},
        Some(policy),
    )
    .await
}

#[cfg(any(all(target_os = "windows", debug_assertions), test))]
fn incident_worker_open_failure_enabled(
    debug_build: bool,
    smoke_rpc: Option<&str>,
    injection: Option<&str>,
) -> bool {
    debug_build && smoke_rpc == Some("1") && injection == Some("1")
}

pub async fn prepare_initial_adapter(
    device_id: String,
    ffmpeg_path: String,
) -> anyhow::Result<InitialAudioSource> {
    // Incident reproduction only: a shipping release cannot enable this hook.
    // Returning through the real acquisition boundary preserves the production
    // backup capture and its diagnostics instead of simulating success.
    #[cfg(all(target_os = "windows", debug_assertions))]
    if incident_worker_open_failure_enabled(
        cfg!(debug_assertions),
        std::env::var("VIDEORC_ENABLE_SMOKE_RPC").as_deref().ok(),
        std::env::var("VIDEORC_INCIDENT_WORKER_OPEN_FAILURE")
            .as_deref()
            .ok(),
    ) {
        anyhow::bail!("Injected incident capture-worker open failure (diagnostic-only)");
    }
    let count = Arc::new(AtomicU64::new(0));
    let producer = prepare_adapter(
        device_id,
        ffmpeg_path,
        Arc::new(AtomicBool::new(false)),
        count.clone(),
    )
    .await?;
    Ok(InitialAudioSource {
        source: InitialInput::Owned { producer, count },
    })
}

/// What a session start may spend until its microphone is ready, a failed
/// capture worker included. The app gives the start 30 s (`backendClient.ts`),
/// and FFmpeg still has to start.
const MICROPHONE_START_SHARE: Duration = Duration::from_secs(22);
const BACKUP_BUDGET_LEAST: Duration = Duration::from_secs(3);

/// How long the backup may take to deliver once the start has spent `spent`.
fn backup_readiness_budget(device_id: &str, spent: Duration) -> Option<Duration> {
    let whole =
        microphone_readiness_budget(device_id) + crate::audio_capture_adapter::BACKUP_SETTLING;
    let budget = whole.min(MICROPHONE_START_SHARE.saturating_sub(spent));
    (budget >= BACKUP_BUDGET_LEAST).then_some(budget)
}

/// Opens the microphone with a plain FFmpeg after the capture worker failed on
/// it with `failed`.
pub async fn prepare_initial_backup(
    device_id: String,
    ffmpeg_path: String,
    failed: &anyhow::Error,
    spent: Duration,
) -> anyhow::Result<InitialAudioSource> {
    if failed
        .chain()
        .any(|error| error.is::<PreparationCleanupPending>())
    {
        anyhow::bail!("The capture worker still holds the microphone.");
    }
    let budget = backup_readiness_budget(&device_id, spent)
        .ok_or_else(|| anyhow::anyhow!("The session start had no time left for it."))?;
    let count = Arc::new(AtomicU64::new(0));
    let producer = prepare_producer_in(
        SourceRole::Microphone,
        move || {
            crate::audio_capture_adapter::open_plain(&ffmpeg_path, &device_id)
                .map(|source| ProducerSource::worker(device_id, source))
        },
        Arc::new(AtomicBool::new(false)),
        count.clone(),
        spawn_owner,
        |_| {},
        Some(ReadinessPolicy {
            budget,
            ..ReadinessPolicy::standard()
        }),
    )
    .await?;
    Ok(InitialAudioSource {
        source: InitialInput::Owned { producer, count },
    })
}

/// #1068: a running microphone carried from a session that is ending to the
/// session that replaces it. A Record pressed while Clips runs stops the Clips
/// session first; without this its bus closed the microphone and the new
/// session opened the same device again, about 1 s of every Windows Record.
///
/// The hand-over opens a window ([`Self::open`]) and offers it to the ending
/// bus ([`SessionAudio::offer_microphone_handover`]). At its end the bus moves
/// its live producer here instead of retiring it, if the window is still the
/// current one. The new session takes it for the same device
/// ([`Self::take`]); whatever it does not take closes when the window closes
/// ([`Self::close`]). Frames queued while no bus reads are stale by then and
/// the next bus discards them, as it does for every source at attach.
#[derive(Default)]
pub struct MicrophoneHandover {
    inner: std::sync::Mutex<HandoverSlot>,
}

#[derive(Default)]
struct HandoverSlot {
    generation: u64,
    open: bool,
    carried: Option<(String, InitialAudioSource)>,
}

/// The ending bus's side of an open [`MicrophoneHandover`] window.
struct HandoverOffer {
    slot: Arc<MicrophoneHandover>,
    generation: u64,
    device_id: String,
    /// The bus's producer count; the carried producer's permit stays on it and
    /// the next bus adopts it with the source.
    count: Arc<AtomicU64>,
}

impl MicrophoneHandover {
    /// Opens a new window, closing (and dropping) anything an earlier one
    /// still holds. Returns the window's generation.
    fn open(&self) -> u64 {
        let (generation, previous) = {
            let mut slot = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            slot.generation += 1;
            slot.open = true;
            (slot.generation, slot.carried.take())
        };
        drop(previous);
        generation
    }

    /// The bus parks its producer here. Refused (and handed back) once the
    /// window it was offered has closed or been replaced.
    #[must_use]
    fn install(
        &self,
        generation: u64,
        producer: ManagedProducer,
        count: Arc<AtomicU64>,
    ) -> Option<ManagedProducer> {
        let mut slot = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !slot.open || slot.generation != generation || slot.carried.is_some() {
            return Some(producer);
        }
        let device_id = producer.device_id.clone();
        slot.carried = Some((
            device_id,
            InitialAudioSource {
                source: InitialInput::Owned { producer, count },
            },
        ));
        None
    }

    /// The carried microphone when it is `device_id`. Another device stays
    /// until the window closes.
    pub fn take(&self, device_id: &str) -> Option<InitialAudioSource> {
        let mut slot = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if slot.carried.as_ref()?.0 != device_id {
            return None;
        }
        slot.carried.take().map(|(_, source)| source)
    }

    /// Closes the window: a microphone nobody took closes now, and a bus that
    /// ends later closes its own. Returns true when one was dropped.
    pub fn close(&self) -> bool {
        let previous = {
            let mut slot = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            slot.open = false;
            slot.generation += 1;
            slot.carried.take()
        };
        let dropped = previous.is_some();
        drop(previous);
        dropped
    }

    /// The producers parked here, for [`cleanup_pending`]'s standby count.
    pub fn owned_producer_count(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .carried
            .as_ref()
            .map_or(0, |(_, source)| source.owned_producer_count())
    }
}

/// #1068: hands the bus's microphone to an open [`MicrophoneHandover`]
/// window. Returns the producer when it stays, for the usual retire. Only a
/// producer that is still running, still has its receiver and is the offered
/// device moves.
#[must_use]
fn carry_microphone(
    producer: ManagedProducer,
    receiver: Option<mpsc::Receiver<AudioFrame>>,
    shared: &std::sync::Mutex<AudioShared>,
) -> Option<ManagedProducer> {
    let Some(offer) = shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .microphone_handover
        .take()
    else {
        return Some(producer);
    };
    let (Some(receiver), true, true) = (
        receiver,
        producer.device_id == offer.device_id,
        producer.completion.as_ref().is_some_and(|c| c.running()),
    ) else {
        return Some(producer);
    };
    let mut producer = producer;
    producer.receiver = Some(receiver);
    if let Some(refused) = offer
        .slot
        .install(offer.generation, producer, offer.count.clone())
    {
        return Some(refused);
    }
    shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .microphone_carried = true;
    tracing::info!("Session audio handed its live microphone to the next session.");
    None
}

pub struct SessionAudio {
    pub fifo_path: PathBuf,
    handle: AudioSwitchHandle,
    system: SystemAudioHandle,
    soundboard: SoundboardHandle,
    processing_settings: AudioProcessingSettingsHandle,
    writer: Option<thread::JoinHandle<()>>,
    finished: mpsc::Receiver<()>,
}

impl std::fmt::Debug for SessionAudio {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionAudio")
            .field("status", &self.status())
            .field("fifo_path", &self.fifo_path)
            .finish_non_exhaustive()
    }
}

impl SessionAudio {
    fn totals(&self) -> Arc<AudioCaptureStats> {
        self.handle
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .totals
            .clone()
    }
    /// Identity and generation are captured under one lock. Atomic PCM counters
    /// may progress, but observations can never combine two source generations.
    pub fn caption_start_eligible(&self) -> bool {
        let shared = self.handle.shared.lock().unwrap_or_else(|p| p.into_inner());
        shared.status.selected_input
            && matches!(
                shared.stats.input_state(),
                NativeAudioInputState::Starting | NativeAudioInputState::Live
            )
    }
    pub fn observation(&self, finalizing: bool) -> AudioObservation {
        let mut shared = self.handle.shared.lock().unwrap_or_else(|p| p.into_inner());
        if finalizing {
            shared.stats.finish_recording_window();
            shared.totals.finish_recording_window();
        }
        let stats = if finalizing {
            &shared.totals
        } else {
            &shared.stats
        };
        AudioObservation {
            generation: shared.status.generation,
            device_name: if finalizing {
                shared.last_selected_name.clone()
            } else {
                shared.status.device_name.clone()
            },
            selected_input: if finalizing {
                shared.ever_selected
            } else {
                shared.status.selected_input
            },
            captured_frames: stats.captured_frames(),
            dropped_frames: stats.dropped_frames(),
            live_peak: stats.live_peak(),
            #[cfg(test)]
            session_peak: stats.session_peak(),
            capture_session_peak: stats.capture_session_peak(),
            received_capture_frames: stats.received_capture_frames(),
            elapsed_secs: stats.recording_window_elapsed_secs(),
            input_state: shared.stats.input_state(),
            source_loss_after_ms: shared.stats.source_loss_after_ms(),
            losses: shared.losses.drain(..).collect(),
            recoveries: shared.recoveries.drain(..).collect(),
            output_stalls: shared.output_stalls.drain(..).collect(),
            sound_missing_ms: shared.missing_sound.claim(Instant::now(), finalizing),
            silence_events: shared.silence_events.drain(..).collect(),
            denoise_events: shared.denoise_events.drain(..).collect(),
        }
    }
    pub fn switch_handle(&self) -> AudioSwitchHandle {
        self.handle.clone()
    }
    /// Plan 069: the session's system-audio slot (prepare, attach, detach,
    /// gain, observation, loss events).
    pub fn system_audio(&self) -> SystemAudioHandle {
        self.system.clone()
    }
    /// Plan 189: the session's soundboard voices (start, stop, the board
    /// level).
    pub fn soundboard(&self) -> SoundboardHandle {
        self.soundboard.clone()
    }
    #[cfg(test)]
    pub async fn attach_system(&self, producer: SystemAudioProducer) -> anyhow::Result<u64> {
        self.system.attach(producer).await
    }
    #[cfg(test)]
    pub async fn detach_system(&self) -> anyhow::Result<Option<u64>> {
        self.system.detach().await
    }
    fn stats(&self) -> Arc<AudioCaptureStats> {
        self.handle
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stats
            .clone()
    }
    pub fn status(&self) -> AudioBusStatus {
        self.handle.status()
    }
    #[cfg(all(test, unix))]
    pub fn has_selected_input(&self) -> bool {
        self.status().selected_input
    }
    #[cfg(all(test, unix))]
    pub fn captured_frames(&self) -> u64 {
        self.stats().captured_frames()
    }
    pub fn input_state(&self) -> NativeAudioInputState {
        self.stats().input_state()
    }
    #[cfg(all(test, unix))]
    pub fn source_loss_after_ms(&self) -> Option<u64> {
        self.stats().source_loss_after_ms()
    }
    /// The microphone producer is still owned: never retired (plan 076).
    #[cfg(test)]
    pub fn microphone_owner_present(&self) -> bool {
        self.handle
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .owner_present
    }
    #[cfg(all(test, unix))]
    pub fn claim_source_loss_event(&self) -> Option<SourceLoss> {
        self.handle
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .losses
            .pop_front()
    }
    /// End capture immediately while preserving the timed PCM pipe until the
    /// video owner closes FFmpeg. This transition is irreversible for a session.
    pub fn request_silent_drain(&self) -> bool {
        self.handle.request_silent_drain()
    }

    /// Plan 157: arms the per-source PCM taps. Call before the bus writes its
    /// first chunk (it waits for the video epoch, so right after attach is
    /// early enough). Replaces any previous taps.
    pub fn set_source_taps(&self, taps: Arc<crate::source_audio_tap::SourceAudioTaps>) {
        let mut shared = self.handle.shared.lock().unwrap_or_else(|p| p.into_inner());
        if shared.sound_ended {
            taps.end_sound();
        }
        shared.source_taps = Some(taps);
    }

    /// #1068: opens a hand-over window on `slot` and asks this bus to park its
    /// microphone there when it ends, instead of closing it. Offered only when
    /// the bus's selected microphone is `device_id`, the device the next
    /// session opens; returns whether it was. Call before the stop.
    pub fn offer_microphone_handover(
        &self,
        slot: &Arc<MicrophoneHandover>,
        device_id: &str,
    ) -> bool {
        // The next session tries the capture worker again.
        if self.stats().is_backup() {
            return false;
        }
        let mut shared = self.handle.shared.lock().unwrap_or_else(|p| p.into_inner());
        let selected = shared.owner_present
            && shared.status.selected_input
            && shared.status.device_id.as_deref() == Some(device_id);
        if !selected || self.handle.stop.load(Ordering::Acquire) {
            return false;
        }
        shared.microphone_handover = Some(HandoverOffer {
            slot: slot.clone(),
            generation: slot.open(),
            device_id: device_id.to_string(),
            count: self.handle.producer_count.clone(),
        });
        true
    }

    pub fn request_stop(&self) {
        self.request_stop_at(Instant::now());
    }

    pub(crate) fn request_stop_at(&self, boundary: Instant) {
        // The instant first, so a bus that sees the flag drains to it.
        let _ = self.handle.stop_requested_at.set(boundary);
        self.handle.stop.store(true, Ordering::Release);
        let stats = self.stats();
        stats.mark_stopped();
        stats.finish_recording_window();
        self.totals().finish_recording_window();
    }
    pub fn processing_settings(&self) -> AudioProcessingSettings {
        self.processing_settings.load()
    }
    pub fn update_processing_settings(&self, settings: AudioProcessingSettings) {
        self.processing_settings.update(settings);
    }
    #[cfg(debug_assertions)]
    pub fn caption_contract_test_injector(
        &self,
    ) -> Option<crate::audio::CaptionContractTestAudioInjector> {
        self.handle
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .caption_injector
            .clone()
    }
}

impl AudioSwitchHandle {
    /// The noise reduction episodes no observation has drained. Retained by
    /// finalization across SessionAudio Drop, so an episode racing Stop
    /// cannot disappear after the pre-teardown stats snapshot.
    pub fn claim_denoise_events(&self) -> Vec<MicrophoneDenoiseSilencedEvent> {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .denoise_events
            .drain(..)
            .collect()
    }

    /// Plan 092 Phase C: the level readings since the previous call, emptying
    /// the windows. The `audio.levels` sampler holds this handle, so reading
    /// levels never takes the recording lock.
    pub fn take_levels(&self) -> BusLevels {
        let mut shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        #[cfg(test)]
        if let Some(observation) = &shared.mix_observation {
            observation
                .lock()
                .unwrap()
                .boundary("levels-before-take", &shared);
        }
        let microphone_silent = shared.microphone_silent;
        let levels = &mut shared.levels;
        let reading = BusLevels {
            microphone: levels.microphone.take(),
            system_audio: levels.system.take(),
            sounds: levels.sounds.take(),
            master: levels.master.take(),
            master_clipped_samples: std::mem::take(&mut levels.master_clipped_samples),
            microphone_silent,
        };
        #[cfg(test)]
        if let Some(observation) = &shared.mix_observation {
            observation
                .lock()
                .unwrap()
                .boundary("levels-after-take", &shared);
        }
        reading
    }

    fn request_silent_drain(&self) -> bool {
        // Share the source-commit linearization point: a racing handoff either
        // completes before this freeze or observes draining and cannot commit.
        let shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        if self.stop.load(Ordering::Acquire) || self.draining.swap(true, Ordering::AcqRel) {
            return false;
        }
        shared.stats.mark_stopped();
        shared.stats.finish_recording_window();
        shared.totals.finish_recording_window();
        true
    }

    pub async fn replace(
        &self,
        request: crate::live_source_switch::SourceSwitchParams,
        ffmpeg_path: String,
        coordinator: Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: Arc<AtomicBool>,
    ) -> anyhow::Result<AudioCommitReceipt> {
        let count = self.producer_count.clone();
        let opening_cancelled = cancelled.clone();
        self.replace_with(request, coordinator, cancelled, move |id: String| {
            let count = count.clone();
            let cancelled = opening_cancelled.clone();
            let ffmpeg_path = ffmpeg_path.clone();
            async move {
                if let Some(device_id) = crate::audio::parse_coreaudio_microphone_id(&id) {
                    if id != format!("microphone:coreaudio:{device_id}") {
                        anyhow::bail!("The microphone ID is not canonical.");
                    }
                    prepare_native_with_readiness(device_id, cancelled, count, true).await
                } else {
                    prepare_adapter(id, ffmpeg_path, cancelled, count).await
                }
            }
        })
        .await
    }

    async fn replace_with<F, Fut>(
        &self,
        request: crate::live_source_switch::SourceSwitchParams,
        coordinator: Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: Arc<AtomicBool>,
        mut open: F,
    ) -> anyhow::Result<AudioCommitReceipt>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<ManagedProducer>>,
    {
        let _cancel_on_drop = OpenCancellation(Some(cancelled.clone()));
        let (disposition, previous_id) = {
            let shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
            if shared.losses.len() >= 32 {
                anyhow::bail!(
                    "Microphone loss events are awaiting delivery; retry after status refresh."
                );
            }
            (
                replacement_disposition(&shared, request.device_id.as_deref()),
                shared.status.device_id.clone(),
            )
        };
        self.ensure_switch_current(&request, &coordinator, &cancelled)?;
        if disposition == ReplacementDisposition::KnownSelfOwnedExclusive {
            // This classification is ownership evidence, not an interpretation
            // of an arbitrary permission/busy error from a different device.
            let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
            self.cutover(
                &request,
                &coordinator,
                &cancelled,
                None,
                HandoffPurpose::Release { closed: closed_tx },
            )
            .await?;
            let receipts = tokio::time::timeout(self.handoff_budget, closed_rx)
                .await
                .map_err(|_| {
                    anyhow::anyhow!("Previous microphone release was not acknowledged.")
                })??;
            self.wait_for_retired_close(&request, &coordinator, &cancelled, receipts)
                .await?;
        }
        let prepared = match request.device_id.clone() {
            None => Ok(None),
            Some(id) => self
                .open_after_retired_close(&request, &coordinator, &cancelled, &mut open, id)
                .await
                .map(Some),
        };
        self.ensure_switch_current(&request, &coordinator, &cancelled)?;
        let result = match prepared {
            Ok(candidate) => {
                self.cutover(
                    &request,
                    &coordinator,
                    &cancelled,
                    candidate,
                    HandoffPurpose::Commit,
                )
                .await
            }
            Err(error) => Err(error),
        };
        if result.is_ok() || disposition == ReplacementDisposition::Concurrent {
            return result;
        }
        // The bus receipt wins a response timeout; never restore over an
        // already committed target or a superseding Stop/layout intent.
        self.ensure_switch_current(&request, &coordinator, &cancelled)?;
        let failure = result.unwrap_err();
        if failure.is::<PreparationCleanupPending>() {
            return Err(failure);
        }
        let target_failure = failure.to_string();
        coordinator
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .set_stage(&request, crate::live_source_switch::SwitchStage::Restoring)
            .map_err(|error| anyhow::anyhow!(error.message()))?;
        let previous = previous_id
            .ok_or_else(|| anyhow::anyhow!("Previous microphone identity is unavailable."))?;
        let restored = open(previous).await;
        self.ensure_switch_current(&request, &coordinator, &cancelled)?;
        match restored {
            Ok(candidate) => {
                self.cutover(
                    &request,
                    &coordinator,
                    &cancelled,
                    Some(candidate),
                    HandoffPurpose::Restore {
                        failure: target_failure.clone(),
                    },
                )
                .await?;
                Err(anyhow::anyhow!(
                    "{target_failure} The previous microphone was restored."
                ))
            }
            Err(error) => Err(anyhow::anyhow!(
                "{target_failure} Restoring the previous microphone also failed: {error}"
            )),
        }
    }

    /// Opens the switch target. A committed switch acknowledges before the
    /// microphone it replaced has closed: that owner releases its pool slot
    /// on its own thread a little later. A further switch in that window
    /// (A to B, then straight on to C) found both slots taken and failed with
    /// "still opening or closing" although only this session's own retired
    /// microphone was closing. When the pool is full, wait for the completion
    /// receipts of this session's retired microphones still closing (the
    /// owner frees its slot before it reports Closed) and always open once
    /// more: a retired owner may have closed between the busy open and the
    /// receipt check, leaving nothing to wait for but a free slot. A second
    /// busy open (a quarantined owner, another session) fails as is.
    async fn open_after_retired_close<F, Fut>(
        &self,
        request: &crate::live_source_switch::SourceSwitchParams,
        coordinator: &Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: &AtomicBool,
        open: &mut F,
        id: String,
    ) -> anyhow::Result<ManagedProducer>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<ManagedProducer>>,
    {
        match open(id.clone()).await {
            Err(error) if error.is::<ProducerPoolBusy>() => {
                let closing = self.closing_retired_microphones();
                self.wait_for_retired_close(request, coordinator, cancelled, closing)
                    .await?;
                open(id).await
            }
            opened => opened,
        }
    }

    /// Completion receipts of the microphones this session retired that are
    /// still closing.
    fn closing_retired_microphones(&self) -> Vec<tokio::sync::watch::Receiver<ProducerCompletion>> {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retiring
            .iter()
            .filter(|(_, completion)| *completion.borrow() == ProducerCompletion::Running)
            .map(|(_, completion)| completion.clone())
            .collect()
    }

    /// Waits up to 5 s for each retired microphone owner to report Closed,
    /// giving up at once if the switch is cancelled or superseded.
    async fn wait_for_retired_close(
        &self,
        request: &crate::live_source_switch::SourceSwitchParams,
        coordinator: &Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: &AtomicBool,
        receipts: Vec<tokio::sync::watch::Receiver<ProducerCompletion>>,
    ) -> anyhow::Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        for mut receipt in receipts {
            loop {
                self.ensure_switch_current(request, coordinator, cancelled)?;
                match *receipt.borrow() {
                    ProducerCompletion::Closed => break,
                    ProducerCompletion::Panicked => anyhow::bail!(
                        "Previous microphone owner failed during cleanup; capture remains unavailable."
                    ),
                    ProducerCompletion::Running => {}
                }
                tokio::select! {
                    changed = receipt.changed() => { changed.map_err(|_| anyhow::anyhow!("Previous microphone cleanup receipt closed unexpectedly."))?; },
                    _ = tokio::time::sleep_until(deadline) => anyhow::bail!("Previous microphone did not close within 5s; its owner remains quarantined."),
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {},
                }
            }
        }
        Ok(())
    }

    fn ensure_switch_current(
        &self,
        request: &crate::live_source_switch::SourceSwitchParams,
        coordinator: &Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: &AtomicBool,
    ) -> anyhow::Result<()> {
        if self.stop.load(Ordering::Acquire)
            || self.draining.load(Ordering::Acquire)
            || cancelled.load(Ordering::Acquire)
        {
            anyhow::bail!("Source change cancelled");
        }
        coordinator
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .validate_commit(request)
            .map_err(|error| anyhow::anyhow!(error.message()))
    }

    async fn cutover(
        &self,
        request: &crate::live_source_switch::SourceSwitchParams,
        coordinator: &Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        cancelled: &Arc<AtomicBool>,
        candidate: Option<ManagedProducer>,
        purpose: HandoffPurpose,
    ) -> anyhow::Result<AudioCommitReceipt> {
        self.ensure_switch_current(request, coordinator, cancelled)?;
        let release = matches!(&purpose, HandoffPurpose::Release { .. });
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        self.commands
            .try_send(AudioSwitchCommand {
                request: request.clone(),
                coordinator: coordinator.clone(),
                cancelled: cancelled.clone(),
                candidate,
                purpose,
                admitted_at: Instant::now(),
                acknowledgement,
            })
            .map_err(|_| {
                anyhow::anyhow!(
                    "The session audio writer is unavailable or already changing sources."
                )
            })?;
        let result = tokio::time::timeout(self.handoff_budget, receipt).await;
        if !release
            && let Some(receipt) = self.status().last_commit
            && receipt.session_id == request.session_id
            && receipt.request_id == request.request_id
        {
            return Ok(receipt);
        }
        result
            .map_err(|_| anyhow::anyhow!("Microphone cutover acknowledgement timed out."))?
            .map_err(|_| anyhow::anyhow!("Session audio stopped before acknowledging cutover."))?
    }
    pub fn status(&self) -> AudioBusStatus {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .status
            .clone()
    }
    pub fn input_state(&self) -> NativeAudioInputState {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stats
            .input_state()
    }
}

impl Drop for SessionAudio {
    fn drop(&mut self) {
        self.request_stop();
        if self.finished.recv_timeout(WRITE_DEADLINE).is_ok() {
            if let Some(writer) = self.writer.take() {
                let _ = writer.join();
            }
        } else {
            // Only uninterruptible native teardown may remain here: FIFO open,
            // writes and epoch waits all observe the stop flag independently.
            tracing::warn!("Session audio cleanup remains quarantined after its 5s deadline.");
        }
        let _ = crate::fifo::cleanup(&self.fifo_path);
    }
}

#[cfg(test)]
pub fn attach(
    source: Option<NativeAudioSource>,
    fifo_path: PathBuf,
    video_epoch: Option<Arc<SessionEpoch>>,
    settings: AudioProcessingSettings,
    source_stall_timeout: Duration,
) -> SessionAudio {
    attach_prepared(
        source.map(InitialAudioSource::warm),
        fifo_path,
        video_epoch,
        settings,
        source_stall_timeout,
    )
}

#[cfg(test)]
pub fn attach_prepared(
    source: Option<InitialAudioSource>,
    fifo_path: PathBuf,
    video_epoch: Option<Arc<SessionEpoch>>,
    settings: AudioProcessingSettings,
    source_stall_timeout: Duration,
) -> SessionAudio {
    attach_prepared_with(
        source,
        fifo_path,
        video_epoch,
        settings,
        source_stall_timeout,
        SessionAudioOptions::default(),
    )
}

/// [`attach_prepared`] with explicit bus timing (plan 069 decisions 8 and
/// 13). The defaults reproduce the pre-mixer bus exactly.
pub fn attach_prepared_with(
    source: Option<InitialAudioSource>,
    fifo_path: PathBuf,
    video_epoch: Option<Arc<SessionEpoch>>,
    settings: AudioProcessingSettings,
    source_stall_timeout: Duration,
    options: SessionAudioOptions,
) -> SessionAudio {
    let stats = Arc::new(AudioCaptureStats::default());
    // The session counts for itself, so it has to be told.
    if source
        .as_ref()
        .is_some_and(|source| source.stats_handle().is_backup())
    {
        stats.mark_backup();
    }
    let shared = Arc::new(std::sync::Mutex::new(AudioShared {
        owner_present: source.is_some(),
        retiring: Vec::new(),
        status: AudioBusStatus {
            selected_input: source.is_some(),
            device_id: source.as_ref().map(InitialAudioSource::device_id),
            device_name: source
                .as_ref()
                .map_or_else(|| "No microphone".into(), |source| source.device_name()),
            ..Default::default()
        },
        stats: stats.clone(),
        totals: Arc::new(AudioCaptureStats::default()),
        ever_selected: source.is_some(),
        last_selected_name: source
            .as_ref()
            .map_or_else(|| "No microphone".into(), |source| source.device_name()),
        losses: VecDeque::new(),
        recoveries: VecDeque::new(),
        output_stalls: VecDeque::new(),
        missing_sound: MissingSound::default(),
        silence_events: VecDeque::new(),
        microphone_silent: false,
        denoise_events: VecDeque::new(),
        system: SystemShared::default(),
        system_stats: Arc::new(AudioCaptureStats::default()),
        mix_clipped_samples: 0,
        levels: BusLevelWindows::default(),
        source_taps: None,
        sound_ended: false,
        microphone_handover: None,
        microphone_carried: false,
        #[cfg(test)]
        caption_observer: None,
        #[cfg(test)]
        after_ramp: None,
        #[cfg(test)]
        cancellation_input: None,
        #[cfg(test)]
        mix_observation: None,
        #[cfg(test)]
        mix_fixture_gate: None,
        #[cfg(test)]
        bus_pause_fixture: None,
        #[cfg(debug_assertions)]
        caption_injector: source.as_ref().and_then(|source| source.caption_injector()),
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let draining = Arc::new(AtomicBool::new(false));
    let processing_settings = AudioProcessingSettingsHandle::new(settings);
    let (finished_tx, finished) = mpsc::sync_channel(1);
    let (commands, command_rx) = mpsc::sync_channel(1);
    let producer_count = source
        .as_ref()
        .map_or_else(|| Arc::new(AtomicU64::new(0)), InitialAudioSource::count);
    let stop_requested_at = Arc::new(OnceLock::new());
    let handle = AudioSwitchHandle {
        commands,
        shared: shared.clone(),
        producer_count: producer_count.clone(),
        stop: stop.clone(),
        stop_requested_at: stop_requested_at.clone(),
        handoff_budget: handoff_budget(options.microphone_delay_frames, options.playout_delay),
        draining: draining.clone(),
    };
    let system_settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings {
        noise_suppression: Default::default(),
        gain_db: crate::protocol::clamp_system_audio_gain_db(options.system_gain_db),
        muted: false,
    });
    let (system_commands, system_command_rx) = mpsc::sync_channel(2);
    let system_count = Arc::new(AtomicU64::new(0));
    let echo_guard = Arc::new(AtomicBool::new(options.echo_guard));
    let system = SystemAudioHandle {
        commands: system_commands,
        shared: shared.clone(),
        settings: system_settings.clone(),
        count: system_count.clone(),
        stop: stop.clone(),
        draining: draining.clone(),
        echo_guard: echo_guard.clone(),
    };
    // Plan 189: presses are small and frequent; the bus visits the channel
    // every chunk, so a few dozen queued is a stalled bus, not a fast drummer.
    let (sound_commands, sound_command_rx) = mpsc::sync_channel(64);
    let sound_volume_db = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
    let soundboard = SoundboardHandle {
        commands: sound_commands,
        volume_db: sound_volume_db.clone(),
        stop: stop.clone(),
        draining: draining.clone(),
    };
    let timing = BusTiming {
        playout_delay: options.playout_delay,
        microphone_delay_frames: options.microphone_delay_frames,
        system_delay_frames: options.system_delay_frames,
    };
    let writer_settings = processing_settings.clone();
    let path = fifo_path.clone();
    OWNED_WRITERS.fetch_add(1, Ordering::AcqRel);
    let writer = thread::spawn(move || {
        struct Owner;
        impl Drop for Owner {
            fn drop(&mut self) {
                OWNED_WRITERS.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let _owner = Owner;
        let sound_end = SoundEnd(shared.clone());
        // Even a failed owner spawn is cleaned up on this bounded writer owner,
        // never on the dispatcher/recording mutex thread.
        let result = source
            .map(|source| source.into_owned(producer_count.clone()))
            .transpose()
            .map_err(|error| io::Error::other(error.to_string()))
            .and_then(|producer| {
                run_bus(
                    producer,
                    &path,
                    video_epoch,
                    command_rx,
                    system_command_rx,
                    BusContext {
                        settings: &writer_settings,
                        system_settings: &system_settings,
                        stop: &stop,
                        stop_requested_at: &stop_requested_at,
                        draining: &draining,
                        source_stall_timeout,
                        timing,
                        shared: &shared,
                        echo_guard: &echo_guard,
                        sound_commands: &sound_command_rx,
                        sound_volume_db: &sound_volume_db,
                    },
                )
            });
        drop(sound_end);
        if let Err(error) = result {
            let stats = shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .stats
                .clone();
            if stop.load(Ordering::Acquire) {
                stats.mark_stopped();
            } else {
                stats.mark_downstream_closed();
            }
            tracing::warn!("Session audio transport ended: {error}");
        }
        let cleanup_deadline = Instant::now() + WRITE_DEADLINE;
        let carried = u64::from(
            shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .microphone_carried,
        );
        if !wait_for_producer_cleanup_to(&producer_count, carried, cleanup_deadline) {
            tracing::warn!(
                "Microphone owner remains quarantined after 5s; next session admission is fenced until actual close."
            );
        }
        if !wait_for_producer_cleanup(&system_count, cleanup_deadline) {
            tracing::warn!(
                "System audio owner remains quarantined after 5s; the next system audio attach is fenced until actual close."
            );
        }
        let _ = finished_tx.send(());
    });
    SessionAudio {
        fifo_path,
        handle,
        system,
        soundboard,
        processing_settings,
        writer: Some(writer),
        finished,
    }
}

/// Tells the separate files that the bus has ended, on every way out of its
/// thread, a panic included.
struct SoundEnd(Arc<std::sync::Mutex<AudioShared>>);

impl Drop for SoundEnd {
    fn drop(&mut self) {
        let mut shared = self.0.lock().unwrap_or_else(|p| p.into_inner());
        shared.sound_ended = true;
        if let Some(taps) = shared.source_taps.as_ref() {
            taps.end_sound();
        }
    }
}

fn valid_fresh_frame(frame: &AudioFrame, now: Instant) -> bool {
    valid_frame_shape(frame)
        && frame.captured_at <= now
        && now.duration_since(frame.captured_at) <= MAX_FRAME_AGE
}

fn valid_frame_shape(frame: &AudioFrame) -> bool {
    frame.sample_rate == NATIVE_AUDIO_SAMPLE_RATE
        && frame.channels == NATIVE_AUDIO_CHANNELS
        && !frame.samples.is_empty()
        && frame.samples.len().is_multiple_of(2)
        && frame.samples.iter().all(|sample| sample.is_finite())
}

/// System-audio freshness is judged by arrival, not by the PTS-derived
/// `captured_at` (PR #477 review). The PTS comes from the output device's
/// clock; a clock that runs fast puts `captured_at` in the future, which the
/// microphone rule reads as stale, and every buffer would then be dropped in
/// silence. A buffer that just arrived is fresh; its PTS still places it. Only
/// a PTS further than [`MAX_FRAME_AGE`] from its arrival, either way, cannot
/// be placed and is stale.
fn valid_system_frame(frame: &AudioFrame, arrived_at: Instant) -> bool {
    let skew = if frame.captured_at >= arrived_at {
        frame.captured_at.duration_since(arrived_at)
    } else {
        arrived_at.duration_since(frame.captured_at)
    };
    valid_frame_shape(frame) && skew <= MAX_FRAME_AGE
}

/// A system source whose buffers keep arriving but none of which can be
/// placed in the mix (stale by arrival, before the epoch, behind the cursor,
/// beyond the ahead cap, duplicate timestamps) for this long is lost, not
/// silent: it fills the loss path (`system-audio-lost`) instead of dropping
/// out unseen. A startup burst trims for well under a second.
const SYSTEM_UNPLAYABLE_LOSS_AFTER: Duration = Duration::from_secs(2);

fn microphone_loss_reason(
    disconnected: bool,
    since_arrival: Duration,
    since_placement: Duration,
    timeout: Duration,
) -> Option<SourceLossReason> {
    if disconnected || since_arrival >= timeout {
        Some(SourceLossReason::CaptureStopped)
    } else if since_placement >= timeout {
        Some(SourceLossReason::TimelineRejected)
    } else {
        None
    }
}

/// Where the cursor would be if the output kept pace with the wall clock.
fn wall_cursor_at(now: Instant, epoch: Instant, playout_delay: Duration) -> u64 {
    (now.saturating_duration_since(epoch)
        .saturating_sub(playout_delay)
        .as_nanos()
        * u128::from(NATIVE_AUDIO_SAMPLE_RATE)
        / 1_000_000_000) as u64
}

/// How the bus judges a packet refused ahead of its cursor (plan 076).
#[derive(Debug, Clone, Copy)]
struct Placement {
    epoch: Instant,
    playout_delay: Duration,
    /// The output is in a stall episode ([`OutputStall`]): a packet that is
    /// on time by the wall clock is not its source's fault.
    output_behind: bool,
    /// How far past the ahead limit capture that is on time by the wall clock
    /// may wait for the cursor ([`OutputStall::backlog_frames`]).
    backlog_frames: u64,
    /// The bus began late and has not caught up yet: what it can't place is
    /// lost to that, and counts as [`BusLosses::began_late`].
    late_start: bool,
}

/// The room of on-time capture that waits for a trailing cursor.
#[derive(Debug, Default, Clone, Copy)]
struct Backlog {
    /// Where the cursor would be had the output kept pace.
    wall_cursor: u64,
    frames: u64,
}
impl Placement {
    fn wall_cursor(&self, now: Instant) -> u64 {
        wall_cursor_at(now, self.epoch, self.playout_delay)
    }

    fn backlog(&self, now: Instant) -> Backlog {
        Backlog {
            wall_cursor: self.wall_cursor(now),
            frames: self.backlog_frames,
        }
    }
}

/// What a buffer has to spare beyond the mix's wait: a capture callback is not
/// exact. Kept small, since it is how much later than its picture a microphone
/// at the very edge is heard.
const MICROPHONE_ARRIVAL_SPARE: Duration = Duration::from_millis(5);

/// What decides how late a microphone's buffers may reach the mix.
#[derive(Debug, Clone, Copy)]
struct MicrophoneRoom {
    playout_delay: Duration,
    /// The microphone's bus delay (plan 069 decision 8), in frames.
    delay_frames: u64,
    /// How far past the chunk being written the bus reads.
    ahead: Duration,
}
impl MicrophoneRoom {
    fn new(playout_delay: Duration, delay_frames: u64, denoise: bool) -> Self {
        Self {
            playout_delay,
            delay_frames,
            ahead: if denoise {
                MICROPHONE_DENOISE_PLAYOUT_HEADROOM
            } else {
                Duration::ZERO
            },
        }
    }

    /// The bus delay for a microphone whose buffers are `age` old (their first
    /// sample) when they are handed over: its own, and only what is missing for
    /// them to arrive before the cursor. With a driver that reports a long
    /// delay every buffer would otherwise be dropped and the take silent.
    fn delay_frames_for(&self, age: Duration) -> u64 {
        if age.is_zero() {
            return self.delay_frames;
        }
        let needed = age + self.ahead + MICROPHONE_ARRIVAL_SPARE;
        let missing = needed.saturating_sub(self.playout_delay);
        self.delay_frames
            .max((missing.as_micros() as u64 * 48).div_ceil(1_000))
    }
}

/// When a source last delivered a buffer, was live, and placed audio (plan
/// 075). Live includes buffers refused only because the output fell behind:
/// the source kept time, so it is not lost.
#[derive(Debug, Clone, Copy)]
struct SourceActivity {
    arrival: Instant,
    live: Instant,
    placed: Instant,
}
impl SourceActivity {
    fn new(now: Instant) -> Self {
        Self {
            arrival: now,
            live: now,
            placed: now,
        }
    }

    /// Issue #3214: the bus did not run for `unwatched`, so it could not see
    /// the source deliver. That time is not the source's silence: the
    /// timers move forward by it, less [`BUS_UNWATCHED_AFTER`], so a bus that
    /// keeps running late still ages a source that really stopped.
    fn excuse_unwatched(&mut self, unwatched: Duration, now: Instant) {
        let excused = unwatched.saturating_sub(BUS_UNWATCHED_AFTER);
        if excused.is_zero() {
            return;
        }
        self.arrival = (self.arrival + excused).min(now);
        self.live = (self.live + excused).min(now);
    }
}

/// The bus looks at its sources every few milliseconds, from the pacing loop
/// and from inside a blocked write. A longer gap between two looks is time
/// Videorc itself did not run: this computer paused or starved the whole
/// backend, the sources' capture threads included (issue #3214). A gap this
/// short is ordinary scheduling on a busy machine.
const BUS_UNWATCHED_AFTER: Duration = Duration::from_millis(250);

/// When the bus last looked at its sources (issue #3214).
#[derive(Debug, Clone, Copy)]
struct BusWatch {
    last_look: Instant,
}
impl BusWatch {
    fn new(now: Instant) -> Self {
        Self { last_look: now }
    }

    /// The whole gap since the last look when the bus did not run for longer
    /// than [`BUS_UNWATCHED_AFTER`], otherwise zero.
    fn look(&mut self, now: Instant) -> Duration {
        let gap = now.saturating_duration_since(self.last_look);
        self.last_look = self.last_look.max(now);
        if gap > BUS_UNWATCHED_AFTER {
            gap
        } else {
            Duration::ZERO
        }
    }
}

/// A source can only be re-anchored this often while its buffers keep
/// failing to place (plan 076).
const REANCHOR_INTERVAL: Duration = Duration::from_secs(10);

/// A source whose buffers keep arriving but cannot be placed (plan 076). It
/// is reported once, re-anchored at most every [`REANCHOR_INTERVAL`], never
/// retired, and reported recovered at its next placed buffer. Only a stopped
/// capture (EOF, a stall, a platform failure) retires a source.
#[derive(Debug, Default)]
struct TimelineFault {
    /// When the fault began, and the source's last placement before it.
    since: Option<(Instant, Instant)>,
    last_reanchor: Option<Instant>,
}
impl TimelineFault {
    /// `true` the first time: the loss is reported once per fault.
    fn begin(&mut self, now: Instant, last_placed: Instant) -> bool {
        if self.since.is_some() {
            return false;
        }
        self.since = Some((now, last_placed));
        true
    }

    /// Whether to drop the source clock now, so its next buffer maps from its
    /// capture time against the epoch, as it did at session start.
    fn reanchor_due(&mut self, now: Instant) -> bool {
        if self.since.is_none()
            || self
                .last_reanchor
                .is_some_and(|at| now.saturating_duration_since(at) < REANCHOR_INTERVAL)
        {
            return false;
        }
        self.last_reanchor = Some(now);
        true
    }

    /// Rebuilding against the same epoch cannot move wall-clock-aligned
    /// packets inside a stalled reader's cap. Wait for output to catch up;
    /// never move fresh audio backward or skip the silence owed to the muxer.
    fn reanchor_after_output_catches_up(&mut self, now: Instant, stall: &OutputStall) -> bool {
        stall.episode.is_none() && self.reanchor_due(now)
    }

    /// The silent gap, once a placement after the fault began ends it.
    fn recovered(&mut self, placed: Instant) -> Option<Duration> {
        let (since, last_placed) = self.since?;
        if placed <= since {
            return None;
        }
        self.since = None;
        Some(placed.saturating_duration_since(last_placed))
    }
}

/// A stall episode starts when the cursor trails the wall clock by this much
/// (250 ms), and ends once it is back within [`OUTPUT_CAUGHT_UP_FRAMES`].
const OUTPUT_STALL_START_FRAMES: u64 = 12_000;
/// 100 ms. A bus paces one 10 ms chunk behind the wall clock, but on a busy
/// machine (exactly when stalls happen) its thread wakes tens of ms late, so
/// a 50 ms line could leave an episode open long after the reader resumed.
const OUTPUT_CAUGHT_UP_FRAMES: u64 = 4_800;
/// An episode excuses its sources this long. An output that stays behind
/// longer is stuck, not stalled, and its sources report the loss.
const OUTPUT_STALL_FORGIVENESS: Duration = Duration::from_secs(15);

/// Output-stall bookkeeping (plan 076). The cursor advances only as the FIFO
/// reader drains; the wall clock does not wait. A bus that has kept pace and
/// then falls behind is in a stall episode: the reader stopped (FFmpeg pauses
/// its audio input while its video input is late), and a buffer that is on
/// time by the wall clock is not its source's fault. A bus that never kept
/// pace has a timeline fault instead (plan 070), which its sources report.
/// One that begins late, but by no more than [`LATE_START_FRAMES`], is in a
/// stall episode from the start ([`OutputStall::begin`]).
#[derive(Debug, Default)]
struct OutputStall {
    kept_pace: bool,
    /// The bus began late and has not caught up yet.
    late_start: bool,
    episode: Option<StallEpisode>,
    /// Issue #3214: time the bus did not run, noticed since the last
    /// observation. The episode open then (or opened by that lag) takes it.
    pause: BusPause,
    /// How long PCM writes waited on the reader since the output last kept
    /// pace.
    write_wait: Duration,
    /// W162: silence the finished episodes' pauses wrote, of each source.
    undelivered: PerSource,
}
#[derive(Debug, Clone, Copy)]
struct StallEpisode {
    started: Instant,
    max_lag: u64,
    lost_before: u64,
    pause: BusPause,
}

/// Frames of the microphone and of system audio, each its own count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PerSource {
    microphone: u64,
    system: u64,
}
impl PerSource {
    fn plus(self, other: Self) -> Self {
        Self {
            microphone: self.microphone + other.microphone,
            system: self.system + other.system,
        }
    }

    /// Never the sum: a second without the microphone and system audio is one
    /// second.
    fn most(self) -> u64 {
        self.microphone.max(self.system)
    }
}

/// W162: the take's missing sound and what was said about it. Every loss to a
/// stalled output or a pause counts, however short: a computer that is slow
/// all the time loses sound in pieces no [`OutputStallReport`] names, or in
/// one stall that never ends. What a capture drops or sends too old does not:
/// a device's clock does that on a fast computer too.
#[derive(Debug, Default)]
struct MissingSound {
    /// Of the source that lost most ([`PerSource::most`]).
    frames: u64,
    /// W424: what each source lost while it was not muted.
    heard: PerSource,
    /// All that each source had lost at the last look.
    seen: PerSource,
    said_ms: u64,
    said_at: Option<Instant>,
}

/// Less than this is not said: a few short gaps are not news.
const MISSING_SOUND_SAY_MS: u64 = 1_000;
/// Said again only once it has doubled, and no sooner than this.
const MISSING_SOUND_SAY_AGAIN_AFTER: Duration = Duration::from_secs(15);

impl MissingSound {
    /// What each source has lost by now. W424: what it lost while `muted`
    /// (microphone, system audio) would have been silent anyway, so nobody
    /// misses it. Asked only when something was lost.
    fn note(&mut self, lost: PerSource, muted: impl FnOnce() -> (bool, bool)) {
        let new = PerSource {
            microphone: lost.microphone.saturating_sub(self.seen.microphone),
            system: lost.system.saturating_sub(self.seen.system),
        };
        if new == PerSource::default() {
            return;
        }
        self.seen = self.seen.plus(new);
        let (microphone_muted, system_muted) = muted();
        self.heard = self.heard.plus(PerSource {
            microphone: if microphone_muted { 0 } else { new.microphone },
            system: if system_muted { 0 } else { new.system },
        });
        self.frames = self.heard.most();
    }

    /// The total when it is time to say it. W424: `finished` always says what
    /// the take ended with, so no "so far" stays behind and the Library has
    /// the whole amount.
    fn claim(&mut self, now: Instant, finished: bool) -> Option<u64> {
        let missing_ms = self.frames * 1_000 / 48_000;
        let due = if finished {
            missing_ms >= MISSING_SOUND_SAY_MS
        } else {
            missing_ms >= MISSING_SOUND_SAY_MS
                && self.said_at.is_none_or(|said_at| {
                    missing_ms >= self.said_ms * 2
                        && now.saturating_duration_since(said_at) >= MISSING_SOUND_SAY_AGAIN_AFTER
                })
        };
        due.then(|| {
            self.said_ms = missing_ms;
            self.said_at = Some(now);
            missing_ms
        })
    }
}

/// What the bus has written so far, running counts in frames.
#[derive(Debug, Clone, Copy, Default)]
struct BusWritten {
    /// Captured frames lost to a stalled output.
    lost: PerSource,
    /// Silence written where the microphone had delivered nothing.
    microphone_silence: u64,
    /// The same for system audio.
    system_silence: u64,
}
impl BusWritten {
    fn so_far(
        timeline: &AudioTimeline,
        system: Option<&SourceSlot>,
        retired: RetiredSystem,
    ) -> Self {
        // A slot that leaves mid-stall takes its timeline with it; what it
        // wrote stays written.
        let system = system.map_or(retired, |slot| retired.with(&slot.timeline));
        Self {
            lost: PerSource {
                microphone: output_stall_losses(&timeline.losses()),
                system: system.lost,
            },
            microphone_silence: timeline.counters.generated_frames,
            system_silence: system.silence,
        }
    }

    /// Of both sources together, as a stall's report counts it.
    fn lost_in_all(&self) -> u64 {
        self.lost.microphone + self.lost.system
    }
}

/// What the session's retired system slots had written, so the counts of
/// [`BusWritten`] only ever grow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RetiredSystem {
    lost: u64,
    silence: u64,
}
impl RetiredSystem {
    fn with(self, timeline: &AudioTimeline) -> Self {
        Self {
            lost: self.lost + output_stall_losses(&timeline.losses()),
            silence: self.silence + timeline.counters.generated_frames,
        }
    }
}

/// Issue #3214: time the bus did not run, and each source's silence count
/// when it began, for a source that was delivering until then. Any other
/// source was quiet or absent already, so its silence is not the pause's.
#[derive(Debug, Clone, Copy, Default)]
struct BusPause {
    unwatched: Duration,
    microphone_silence_before: Option<u64>,
    system_silence_before: Option<u64>,
    /// What was lost until then: a loss after it is part of the silence.
    lost_before: PerSource,
}
impl BusPause {
    /// The bus sees at `now` that it did not run for `unwatched`; each source
    /// last placed audio at the time given for it.
    fn noticed(
        unwatched: Duration,
        now: Instant,
        written: BusWritten,
        microphone_placed: Option<Instant>,
        system_placed: Option<Instant>,
    ) -> Self {
        let delivering = |placed: Option<Instant>| {
            placed.is_some_and(|placed| {
                now.saturating_duration_since(placed) <= unwatched + BUS_UNWATCHED_AFTER
            })
        };
        Self {
            unwatched,
            microphone_silence_before: delivering(microphone_placed)
                .then_some(written.microphone_silence),
            system_silence_before: delivering(system_placed).then_some(written.system_silence),
            lost_before: written.lost,
        }
    }

    /// A later pause of the same episode: silence counts from the first.
    fn add(&mut self, later: Self) {
        self.unwatched += later.unwatched;
        if self.microphone_silence_before.is_none() {
            self.microphone_silence_before = later.microphone_silence_before;
            self.lost_before.microphone = later.lost_before.microphone;
        }
        if self.system_silence_before.is_none() {
            self.system_silence_before = later.system_silence_before;
            self.lost_before.system = later.lost_before.system;
        }
    }

    /// The silence written since the pause, of the source that had most.
    fn silence(&self, written: BusWritten) -> u64 {
        let since =
            |before: Option<u64>, now: u64| before.map_or(0, |before| now.saturating_sub(before));
        since(self.microphone_silence_before, written.microphone_silence)
            .max(since(self.system_silence_before, written.system_silence))
    }

    /// W162: of each source, the silence since the pause that no loss
    /// explains, for no longer than the pause lasted. What it captured and
    /// handed over too late is lost and silent, and counts once, as lost.
    fn undelivered(&self, written: BusWritten) -> PerSource {
        let of = |silence_before: Option<u64>, silence: u64, lost_before: u64, lost: u64| {
            silence_before.map_or(0, |before| {
                silence
                    .saturating_sub(before)
                    .saturating_sub(lost.saturating_sub(lost_before))
                    .min(self.unwatched.as_millis() as u64 * 48)
            })
        };
        PerSource {
            microphone: of(
                self.microphone_silence_before,
                written.microphone_silence,
                self.lost_before.microphone,
                written.lost.microphone,
            ),
            system: of(
                self.system_silence_before,
                written.system_silence,
                self.lost_before.system,
                written.lost.system,
            ),
        }
    }
}
impl OutputStall {
    /// W242: the bus begins, `lag` after its first chunk was due. That is time
    /// it did not run. Beginning later than [`LATE_START_FRAMES`] looks like
    /// plan 070's old epoch, so that lag excuses no source. What it costs
    /// counts either way ([`BusLosses::began_late`]); a source's silence does
    /// not, since it may not have delivered yet.
    fn begin(now: Instant, lag: u64) -> Self {
        let behind = Duration::from_nanos(lag * 1_000_000_000 / 48_000);
        Self {
            kept_pace: lag <= LATE_START_FRAMES,
            late_start: lag > OUTPUT_CAUGHT_UP_FRAMES,
            episode: (lag >= OUTPUT_STALL_START_FRAMES).then(|| StallEpisode {
                started: now.checked_sub(behind).unwrap_or(now),
                max_lag: lag,
                lost_before: 0,
                pause: BusPause {
                    unwatched: behind,
                    ..BusPause::default()
                },
            }),
            ..Self::default()
        }
    }

    /// How far past the ahead limit on-time capture may wait for the cursor. A
    /// trailing cursor means a stalled reader once the output has kept pace
    /// (plan 257 S1), or a late start until it has caught up (W242). Otherwise
    /// the timeline is at fault, and the plain limit holds.
    fn backlog_frames(&self) -> u64 {
        match (self.late_start, self.kept_pace) {
            (true, true) => LATE_START_BACKLOG_FRAMES,
            (true, false) => LATE_START_FRAMES,
            (false, true) => OUTPUT_BACKLOG_FRAMES,
            (false, false) => 0,
        }
    }

    /// Queued capture before this sample is stale. What the trailing cursor
    /// has yet to reach is not (plan 257 S1), so the floor leaves room for all
    /// the backlog may hold.
    fn stale_floor(&self, wall_cursor: u64) -> u64 {
        wall_cursor.saturating_sub(self.kept_frames())
    }

    fn kept_frames(&self) -> u64 {
        let backlog = if self.late_start {
            LATE_START_BACKLOG_FRAMES
        } else {
            OUTPUT_BACKLOG_FRAMES
        };
        MAX_BUFFERED_FRAMES + backlog
    }

    /// How long the chunk at `cursor` keeps its sound while the reader takes
    /// nothing: until [`Self::stale_floor`] has passed it, as for the capture
    /// queued behind it. FFmpeg places this sound by counting samples, so what
    /// is written late still lands in its place, and silence would come no
    /// sooner.
    fn chunk_kept_for(&self, cursor: u64, wall_cursor: u64) -> Duration {
        let left = (cursor + CHUNK_FRAMES as u64 + self.kept_frames()).saturating_sub(wall_cursor);
        let left = Duration::from_nanos(left * 1_000_000_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE));
        left.max(CHUNK_KEPT_AT_LEAST)
    }

    /// `lag` is how far the cursor trails the wall clock.
    fn observe(
        &mut self,
        now: Instant,
        lag: u64,
        written: BusWritten,
    ) -> Option<OutputStallReport> {
        let pause = std::mem::take(&mut self.pause);
        if let Some(episode) = self.episode.as_mut() {
            episode.pause.add(pause);
        }
        if lag <= OUTPUT_CAUGHT_UP_FRAMES {
            self.kept_pace = true;
            self.late_start = false;
            let report = self.finish(now, written);
            self.write_wait = Duration::ZERO;
            return report;
        }
        match self.episode.as_mut() {
            Some(episode) => episode.max_lag = episode.max_lag.max(lag),
            None if self.kept_pace && lag >= OUTPUT_STALL_START_FRAMES => {
                // The reader stopped about `lag` ago, or the bus itself did
                // not run for `unwatched` of it.
                let behind = Duration::from_nanos(lag * 1_000_000_000 / 48_000);
                self.episode = Some(StallEpisode {
                    started: now.checked_sub(behind).unwrap_or(now),
                    max_lag: lag,
                    lost_before: written.lost_in_all(),
                    pause,
                });
            }
            None => {}
        }
        None
    }

    /// Issue #3214: the bus did not run for a while (see [`BusWatch`]).
    fn note_pause(&mut self, pause: BusPause) {
        self.pause.add(pause);
    }

    fn output_behind(&self, now: Instant) -> bool {
        self.kept_pace
            && self.episode.is_some_and(|episode| {
                now.saturating_duration_since(episode.started) < OUTPUT_STALL_FORGIVENESS
            })
    }

    fn finish(&mut self, now: Instant, written: BusWritten) -> Option<OutputStallReport> {
        let episode = self.episode.take()?;
        let duration = now.saturating_duration_since(episode.started);
        let lost = written.lost_in_all().saturating_sub(episode.lost_before);
        let unwatched_ms = episode.pause.unwatched.as_millis() as u64;
        // What a source captured during a pause and handed over late is lost
        // and written as silence: it counts once, as lost. The rest of the
        // silence is the pause's for no longer than the pause lasted.
        let undelivered = episode
            .pause
            .silence(written)
            .saturating_sub(lost)
            .min(unwatched_ms * 48);
        self.undelivered = self.undelivered.plus(episode.pause.undelivered(written));
        Some(OutputStallReport {
            duration_ms: duration.as_millis() as u64,
            max_lag_ms: episode.max_lag * 1_000 / 48_000,
            lost_ms: (lost + undelivered) * 1_000 / 48_000,
            ended_at: now,
            write_wait_ms: self.write_wait.min(duration).as_millis() as u64,
            unwatched_ms,
        })
    }

    /// W162: the sound each source misses so far. An episode that is still open
    /// counts.
    fn sound_missing(&self, written: BusWritten) -> PerSource {
        let open = self.episode.map_or(PerSource::default(), |episode| {
            episode.pause.undelivered(written)
        });
        written.lost.plus(self.undelivered).plus(open)
    }

    /// Issue #3214: a PCM write waited `wait` on the reader.
    fn note_write_wait(&mut self, wait: Duration) {
        self.write_wait += wait;
    }
}

/// Captured frames a source lost to a stalled output: refused on time,
/// discarded once the wall clock passed them, or written as stale silence, or
/// to a bus that began late.
fn output_stall_losses(losses: &BusLosses) -> u64 {
    losses.dropped_output_behind
        + losses.discarded_behind_cap
        + losses.stale_written
        + losses.began_late
}

/// A stall that silenced less audio than this is logged only: a 10-30 ms
/// stale chunk under ordinary pressure is not news for the streamer.
const OUTPUT_STALL_REPORT_MS: u64 = 250;

/// Logs one stall episode; one that cost audible audio is queued for a
/// health event.
fn publish_output_stall(shared: &std::sync::Mutex<AudioShared>, report: OutputStallReport) {
    if report.lost_ms < OUTPUT_STALL_REPORT_MS {
        tracing::info!(
            duration_ms = report.duration_ms,
            max_lag_ms = report.max_lag_ms,
            lost_ms = report.lost_ms,
            unwatched_ms = report.unwatched_ms,
            "Session audio output fell behind and caught up without an audible gap."
        );
        return;
    }
    if report.mostly_unwatched() {
        tracing::warn!(
            duration_ms = report.duration_ms,
            max_lag_ms = report.max_lag_ms,
            lost_ms = report.lost_ms,
            unwatched_ms = report.unwatched_ms,
            "Session audio fell behind because the audio bus itself did not run (this computer paused or starved the backend); what its sources did not deliver or delivered too late is silent."
        );
    } else {
        tracing::warn!(
            duration_ms = report.duration_ms,
            max_lag_ms = report.max_lag_ms,
            lost_ms = report.lost_ms,
            unwatched_ms = report.unwatched_ms,
            "Session audio output stalled (the FIFO reader stopped draining); captured audio in the gap was replaced with silence and every source kept running."
        );
    }
    shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .output_stalls
        .push_back(report);
}

/// Queues the microphone's loss event, once per loss (the stats claim it).
fn push_microphone_loss(
    shared: &std::sync::Mutex<AudioShared>,
    stats: &AudioCaptureStats,
    reason: SourceLossReason,
    generation: u64,
    detail: Option<String>,
) {
    if let Some(after_ms) = stats.claim_source_loss_event() {
        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
        let device_name = shared.status.device_name.clone();
        // Admission backpressure bounds losses without dropping an
        // unreported generation's event during rapid replacement.
        shared.losses.push_back(SourceLoss {
            reason,
            generation,
            device_name,
            after_ms,
            detail,
        });
    }
}

/// Acts on one system-slot observation at bus sample `cursor` (plan 076). A
/// stopped capture ramps out; a timeline loss is reported while the slot
/// stays in the mix, and so is its recovery.
fn handle_slot_health(
    slot: &mut SourceSlot,
    health: SlotHealth,
    cursor: u64,
    shared: &std::sync::Mutex<AudioShared>,
) {
    match health {
        SlotHealth::Healthy => {}
        SlotHealth::Stopped(reason) => {
            if slot.exit.is_none() {
                tracing::warn!(
                    "System audio source lost at sample {cursor}; the session continues on the microphone: {reason}"
                );
                slot.begin_exit(SlotExit::Lost {
                    cutover_sample: cursor,
                    kind: SourceLossReason::CaptureStopped,
                    reason,
                });
            }
        }
        SlotHealth::TimelineLost(reason) => {
            tracing::warn!(
                "System audio could not be placed at sample {cursor}; it stays in the mix and re-anchors: {reason}"
            );
            shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .system
                .losses
                .push_back(SystemAudioLoss {
                    device_name: slot.producer.device_name.clone(),
                    kind: SourceLossReason::TimelineRejected,
                    reason,
                    at_sample: cursor,
                });
        }
        SlotHealth::Recovered { gap } => {
            let gap_ms = gap.as_millis() as u64;
            tracing::info!(gap_ms, "System audio is placed again at sample {cursor}.");
            shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .system
                .recoveries
                .push_back(SystemAudioRecovery {
                    gap_ms,
                    at_sample: cursor,
                });
        }
    }
}

/// What a source captured before the bus knew when the recording started. The
/// start is told a little after the moment it names, by a busy computer much
/// later, so what arrives meanwhile can already belong to the recording.
#[derive(Debug, Default)]
struct EarlySound {
    frames: VecDeque<AudioFrame>,
    /// From when to when the source captured what had to go, as far as it did
    /// so without a pause.
    gone: Option<(Instant, Instant)>,
}

/// The most buffers [`EarlySound`] holds, also from a device whose capture
/// times are wrong and never grow old.
const EARLY_SOUND_PACKETS: usize = 2_048;
/// Buffers this close together were captured without a pause.
const EARLY_SOUND_PAUSE: Duration = Duration::from_millis(50);

impl EarlySound {
    /// Takes what has arrived. Older than [`MAX_FRAME_AGE`] is stale for the
    /// bus and goes.
    fn keep(&mut self, receiver: &mpsc::Receiver<AudioFrame>, now: Instant) {
        self.frames.extend(receiver.try_iter());
        while let Some(frame) = self.frames.front() {
            let end = frame.captured_at;
            let old = now.saturating_duration_since(end) > MAX_FRAME_AGE;
            if !old && self.frames.len() <= EARLY_SOUND_PACKETS {
                break;
            }
            if old {
                let start = end.checked_sub(frame.duration()).unwrap_or(end);
                let from = match self.gone {
                    Some((from, to)) if start <= to + EARLY_SOUND_PAUSE => from,
                    _ => start,
                };
                self.gone = Some((from, end));
            }
            self.frames.pop_front();
        }
    }

    /// The recording started at `epoch`: what ended before it is not part of
    /// it. Returns the frames since then that had to go.
    fn start_at(&mut self, epoch: Instant) -> u64 {
        self.frames.retain(|frame| frame.captured_at > epoch);
        self.gone.take().map_or(0, |(from, to)| {
            let position = |at| wall_cursor_at(at, epoch, Duration::ZERO);
            position(to).saturating_sub(position(from))
        })
    }

    /// The source's next buffer, these first.
    fn next(
        &mut self,
        receiver: &mpsc::Receiver<AudioFrame>,
    ) -> Result<AudioFrame, mpsc::TryRecvError> {
        match self.frames.pop_front() {
            Some(frame) => Ok(frame),
            None => receiver.try_recv(),
        }
    }
}

/// Drains every pending producer frame into the timeline. Returns `true` when
/// the producer channel is disconnected. Called from the pacing loop and from
/// inside a blocked FIFO write, so a bursty reader never starves ingestion.
#[allow(clippy::too_many_arguments)]
fn ingest_pending(
    early: &mut EarlySound,
    receiver: &mpsc::Receiver<AudioFrame>,
    timeline: &mut AudioTimeline,
    clock: &mut Option<SourceClock>,
    generation: u64,
    placement: Placement,
    settings: &AudioProcessingSettingsHandle,
    delay_frames: impl Fn() -> u64,
    stats: &AudioCaptureStats,
    totals: &AudioCaptureStats,
    activity: &mut SourceActivity,
) -> bool {
    let epoch = placement.epoch;
    loop {
        match early.next(receiver) {
            Ok(frame) => {
                let now = Instant::now();
                activity.arrival = now;
                if !valid_fresh_frame(&frame, now) {
                    let frames = frame.frame_count() as u64;
                    timeline.counters.discarded_frames += frames;
                    timeline.losses.discarded_stale += frames;
                    let end = wall_cursor_at(frame.captured_at, epoch, Duration::ZERO);
                    timeline.note_lost((end + delay_frames()).saturating_sub(frames), frames);
                    if placement.late_start && frame.captured_at <= now && valid_frame_shape(&frame)
                    {
                        timeline.note_began_late(frame.captured_at, frames, epoch);
                    }
                    continue;
                }
                let trimmed = crate::audio::trim_audio_frame_before_epoch(frame, epoch);
                timeline.counters.discarded_frames += trimmed.discarded_frames;
                timeline.losses.discarded_before_epoch += trimmed.discarded_frames;
                let Some(mut frame) = trimmed.frame else {
                    continue;
                };
                // Read for this very frame: the capture tells its age before it
                // hands the frame over, and the microphone may have changed
                // since the pass began.
                let delay_frames = delay_frames();
                let clock = clock.get_or_insert_with(|| {
                    let clock = SourceClock::new(&frame, epoch).with_delay(delay_frames);
                    tracing::info!(
                        epoch_age_ms = now.saturating_duration_since(epoch).as_millis() as u64,
                        mapped_start = clock.mapped_end.round() as u64 + delay_frames,
                        cursor = timeline.cursor(),
                        "Microphone timeline initialized"
                    );
                    clock
                });
                clock.follow_delay(delay_frames);
                let Some((start, frames)) = clock.interval(&frame) else {
                    let frames = frame.frame_count() as u64;
                    timeline.counters.discarded_frames += frames;
                    timeline.losses.discarded_duplicate += frames;
                    continue;
                };
                // Capture health follows valid source delivery, even when output
                // placement drops PCM during a stall. Never use the processed
                // meter to diagnose a silent or permission-blocked device.
                let peak = frame
                    .samples
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
                let captured_at = frame.captured_at;
                stats.record_capture_evidence(frame.frame_count() as u64, peak);
                totals.record_capture_evidence(frame.frame_count() as u64, peak);
                // However long it now waits: a mute goes by when it was captured.
                let without_times = frame.captured_within.is_some();
                if settings.silence_muted(&mut frame) && without_times {
                    timeline.silenced_to = timeline.silenced_to.max(start + frames as u64);
                }
                match timeline.push_outcome_at(
                    generation,
                    start,
                    resample_frame(frame, frames),
                    placement.backlog(now),
                ) {
                    PushOutcome::Placed => {
                        activity.placed = now;
                        activity.live = now;
                        stats.mark_live();
                    }
                    PushOutcome::AheadOfCap { end, frames } => {
                        if placement.output_behind
                            && timeline.on_time_by_wall_clock(
                                end,
                                frames,
                                placement.wall_cursor(now),
                            )
                        {
                            activity.live = now;
                        } else if placement.late_start {
                            timeline.note_began_late(captured_at, frames, epoch);
                        }
                    }
                    PushOutcome::Rejected => {}
                }
            }
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => return true,
        }
    }
}

/// Worst-case pacing observed by one bus run; logged with the loss split.
#[derive(Debug, Default, Clone, Copy)]
struct BusDiagnostics {
    max_write_stall: Duration,
    max_lateness: Duration,
}

// Observation only: these owners exist in the five timed mixer fixtures, never
// in a production bus. Counter boundaries survive omitted individual chunks.
// Lock order is AudioShared -> observation; producer observations never acquire
// AudioShared. Instrumented fixtures can incur observation-lock overhead.
#[cfg(test)]
#[derive(Clone, Copy)]
struct MixCounterSnapshot {
    cursor: u64,
    microphone: AudioBusCounters,
    microphone_losses: BusLosses,
    system: Option<(AudioBusCounters, BusLosses)>,
    diagnostics: BusDiagnostics,
}

#[cfg(test)]
impl MixCounterSnapshot {
    fn capture(
        timeline: &AudioTimeline,
        system: Option<&SourceSlot>,
        diagnostics: BusDiagnostics,
    ) -> Self {
        Self {
            cursor: timeline.cursor(),
            microphone: timeline.counters(),
            microphone_losses: timeline.losses(),
            system: system.map(|slot| (slot.timeline.counters(), slot.timeline.losses())),
            diagnostics,
        }
    }

    fn value(self) -> serde_json::Value {
        serde_json::json!({
            "cursor": self.cursor, "microphone": self.microphone,
            "microphoneLosses": mix_loss_values(self.microphone_losses, BusLosses::default()),
            "system": self.system.map(|(counters, losses)| serde_json::json!({
                "counters": counters, "losses": mix_loss_values(losses, BusLosses::default())
            })),
            "maxWriteStallUs": self.diagnostics.max_write_stall.as_micros(),
            "maxLatenessUs": self.diagnostics.max_lateness.as_micros()
        })
    }
}

#[cfg(test)]
fn mix_loss_values(after: BusLosses, before: BusLosses) -> serde_json::Value {
    serde_json::json!({
        "aheadOfCap": after.dropped_ahead_of_cap.saturating_sub(before.dropped_ahead_of_cap),
        "outputBehind": after.dropped_output_behind.saturating_sub(before.dropped_output_behind),
        "malformed": after.dropped_malformed.saturating_sub(before.dropped_malformed),
        "producerFull": after.producer_queue_full.saturating_sub(before.producer_queue_full),
        "stale": after.discarded_stale.saturating_sub(before.discarded_stale),
        "beforeEpoch": after.discarded_before_epoch.saturating_sub(before.discarded_before_epoch),
        "overlap": after.discarded_overlap.saturating_sub(before.discarded_overlap),
        "duplicate": after.discarded_duplicate.saturating_sub(before.discarded_duplicate),
        "behindCap": after.discarded_behind_cap.saturating_sub(before.discarded_behind_cap),
        "staleWritten": after.stale_written.saturating_sub(before.stale_written)
    })
}

#[cfg(test)]
#[derive(Default)]
struct MixDeliveryObservation {
    packets: u64,
    frames: u64,
    first_end_frame: Option<u64>,
    last_end_frame: Option<u64>,
    max_send_lateness_us: u128,
    late_playout_frames: u64,
    late_100ms_frames: u64,
}

// Opt-in source-clock evidence. Caps include boundary rows and both roles;
// no PCM or arbitrary strings are retained. Additional fixed bookkeeping is
// two rolling excluded delivery candidates and one excluded writer candidate,
// plus the existing observation first/last/window snapshots; the output caps
// are not a claim about total internal storage. Vector insertion is observation-lock
// order only: role-local packet ordinals and writer ordinals are the owners.
#[cfg(test)]
const MIX_TRACE_RECORD_CAP: usize = 256;
#[cfg(test)]
const MIX_TRACE_ZERO_CAP: usize = 64;
#[cfg(test)]
const MIX_TRACE_JSON_LIMIT: usize = 2 * 1024 * 1024;

#[cfg(test)]
#[derive(Clone, Copy)]
enum MixTracePosition {
    Predecessor,
    Intersecting,
    Successor,
}

#[cfg(test)]
impl MixTracePosition {
    fn value(self) -> &'static str {
        match self {
            Self::Predecessor => "predecessor",
            Self::Intersecting => "intersecting",
            Self::Successor => "successor",
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct MixDeliveryRecord {
    role: usize,
    ordinal: u64,
    intended_end_frame: u64,
    frames: u64,
    device_timestamp_us: u64,
    post_send_us: Option<u64>,
    send_lateness_us: Option<u64>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct MixWriteRecord {
    ordinal: u64,
    preceding_after: Option<MixCounterSnapshot>,
    before: MixCounterSnapshot,
    after: MixCounterSnapshot,
    publication_checkpoint_us: Option<u64>,
    stale_from_frame: Option<u64>,
}

#[cfg(test)]
struct MixWindowTrace {
    window: (u64, u64),
    deliveries: Vec<(MixTracePosition, MixDeliveryRecord)>,
    writes: Vec<(MixTracePosition, MixWriteRecord)>,
    delivery_predecessor: [Option<MixDeliveryRecord>; 2],
    delivery_started: [bool; 2],
    delivery_predecessor_observed: [Option<bool>; 2],
    delivery_successor: [bool; 2],
    write_predecessor: Option<MixWriteRecord>,
    write_started: bool,
    write_predecessor_observed: Option<bool>,
    write_successor: bool,
    eligible_deliveries: u64,
    omitted_deliveries: u64,
    excluded_deliveries: u64,
    eligible_writes: u64,
    omitted_writes: u64,
    excluded_writes: u64,
}

#[cfg(test)]
impl MixWindowTrace {
    fn new(from: u64, to: u64) -> Self {
        assert!(from < to);
        Self {
            window: (from, to),
            deliveries: Vec::with_capacity(MIX_TRACE_RECORD_CAP),
            writes: Vec::with_capacity(MIX_TRACE_RECORD_CAP),
            delivery_predecessor: [None; 2],
            delivery_started: [false; 2],
            delivery_predecessor_observed: [None; 2],
            delivery_successor: [false; 2],
            write_predecessor: None,
            write_started: false,
            write_predecessor_observed: None,
            write_successor: false,
            eligible_deliveries: 0,
            omitted_deliveries: 0,
            excluded_deliveries: 0,
            eligible_writes: 0,
            omitted_writes: 0,
            excluded_writes: 0,
        }
    }

    fn retain_delivery(&mut self, position: MixTracePosition, record: MixDeliveryRecord) {
        self.eligible_deliveries += 1;
        if self.deliveries.len() < MIX_TRACE_RECORD_CAP {
            self.deliveries.push((position, record));
        } else {
            self.omitted_deliveries += 1;
        }
    }

    fn delivered(&mut self, record: MixDeliveryRecord) {
        let role = record.role;
        let start = record.intended_end_frame.saturating_sub(record.frames);
        let (from, to) = self.window;
        if record.intended_end_frame <= from {
            self.excluded_deliveries += 1;
            if !self.delivery_started[role] {
                self.delivery_predecessor[role] = Some(record);
            }
            return;
        }
        if !self.delivery_started[role] {
            self.delivery_started[role] = true;
            self.delivery_predecessor_observed[role] =
                Some(self.delivery_predecessor[role].is_some());
            if let Some(preceding) = self.delivery_predecessor[role].take() {
                self.excluded_deliveries -= 1;
                self.retain_delivery(MixTracePosition::Predecessor, preceding);
            }
        }
        if start < to {
            self.retain_delivery(MixTracePosition::Intersecting, record);
        } else if !self.delivery_successor[role] {
            self.delivery_successor[role] = true;
            self.retain_delivery(MixTracePosition::Successor, record);
        } else {
            self.excluded_deliveries += 1;
        }
    }

    fn retain_write(&mut self, position: MixTracePosition, record: MixWriteRecord) {
        self.eligible_writes += 1;
        if self.writes.len() < MIX_TRACE_RECORD_CAP {
            self.writes.push((position, record));
        } else {
            self.omitted_writes += 1;
        }
    }

    fn completed(&mut self, record: MixWriteRecord) {
        let (from, to) = self.window;
        if record.after.cursor <= from {
            self.excluded_writes += 1;
            if !self.write_started {
                self.write_predecessor = Some(record);
            }
            return;
        }
        if !self.write_started {
            self.write_started = true;
            self.write_predecessor_observed = Some(self.write_predecessor.is_some());
            if let Some(preceding) = self.write_predecessor.take() {
                self.excluded_writes -= 1;
                self.retain_write(MixTracePosition::Predecessor, preceding);
            }
        }
        if record.before.cursor < to {
            self.retain_write(MixTracePosition::Intersecting, record);
        } else if !self.write_successor {
            self.write_successor = true;
            self.retain_write(MixTracePosition::Successor, record);
        } else {
            self.excluded_writes += 1;
        }
    }

    /// Frames of the window the bus wrote as silence because the FIFO held
    /// that chunk's write for too long (`stale_written`), or `None` while a
    /// write in the window is untraced or the bus has not written past it.
    fn stale_written_frames(&self) -> Option<u64> {
        if self.omitted_writes > 0 || !self.write_successor {
            return None;
        }
        let (from, to) = self.window;
        Some(
            self.writes
                .iter()
                .filter_map(|(_, write)| {
                    let stale = write.stale_from_frame?;
                    Some(write.after.cursor.min(to).saturating_sub(stale.max(from)))
                })
                .sum(),
        )
    }

    // Called only after bus.finish(), borrowing the original finished PCM.
    // Missing samples are never filled with zeros. Runs close at the available
    // window end, including a run extending to the requested end.
    fn zero_ranges(&self, samples: &[f32]) -> serde_json::Value {
        let (from, to) = self.window;
        let available = samples.len() as u64 / 2;
        let end = to.min(available);
        let mut ranges = Vec::with_capacity(MIX_TRACE_ZERO_CAP);
        let mut omitted = 0_u64;
        let mut eligible = 0_u64;
        for channel in 0..2 {
            let mut start = None;
            for frame in from.min(available)..end {
                if samples[frame as usize * 2 + channel] == 0.0 {
                    start.get_or_insert(frame);
                } else if let Some(start) = start.take() {
                    eligible += 1;
                    if ranges.len() < MIX_TRACE_ZERO_CAP {
                        ranges.push((channel, start, frame));
                    } else {
                        omitted += 1;
                    }
                }
            }
            if let Some(start) = start {
                eligible += 1;
                if ranges.len() < MIX_TRACE_ZERO_CAP {
                    ranges.push((channel, start, end));
                } else {
                    omitted += 1;
                }
            }
        }
        let covered = end.saturating_sub(from.min(available));
        serde_json::json!({
            "ranges": ranges.iter().map(|(channel, from, to)| serde_json::json!({
                "channel": if *channel == 0 { "left" } else { "right" }, "from": from, "to": to
            })).collect::<Vec<_>>(),
            "eligibleRanges": eligible, "omittedRanges": omitted,
            "availableFrames": available, "inspectedFramesPerChannel": covered,
            "missingFramesPerChannel": (to - from).saturating_sub(covered),
            "complete": omitted == 0 && covered == to - from,
            "trailingUnpairedSample": !samples.len().is_multiple_of(2)
        })
    }

    fn value(&self, samples: &[f32]) -> serde_json::Value {
        serde_json::json!({
            "window": self.window,
            "deliveryBoundary": "post-send-observation-not-ingestion-ack",
            "writeBoundary": "post-publication-checkpoint-not-fifo-return",
            "timestampDomain": "monotonic-microseconds-since-bus-epoch",
            "unrepresentableOrBeforeEpochTimestamp": "null",
            "globalCausalOrderKnown": false,
            "deliveryRecordCapCombinedRoles": MIX_TRACE_RECORD_CAP,
            "writeRecordCap": MIX_TRACE_RECORD_CAP,
            "zeroRangeCapCombinedChannels": MIX_TRACE_ZERO_CAP,
            "jsonByteLimit": MIX_TRACE_JSON_LIMIT,
            "eligibleDeliveries": self.eligible_deliveries, "omittedDeliveries": self.omitted_deliveries,
            "excludedDeliveries": self.excluded_deliveries,
            "eligibleWrites": self.eligible_writes, "omittedWrites": self.omitted_writes,
            "excludedWrites": self.excluded_writes,
            "completeDeliveryRetention": self.omitted_deliveries == 0,
            "completeWriteRetention": self.omitted_writes == 0,
            "deliveryRolesReachedWindow": self.delivery_started,
            "deliveryPredecessorObserved": self.delivery_predecessor_observed,
            "deliverySuccessorObserved": self.delivery_successor,
            "writeReachedWindow": self.write_started,
            "writePredecessorObserved": self.write_predecessor_observed, "writeSuccessorObserved": self.write_successor,
            "deliveries": self.deliveries.iter().map(|(position, record)| serde_json::json!({
                "position": position.value(),
                "role": if record.role == 0 { "microphone" } else { "system" },
                "ordinal": record.ordinal, "intendedEndFrame": record.intended_end_frame,
                "frames": record.frames, "deviceTimestampUs": record.device_timestamp_us,
                "postSendObservationUs": record.post_send_us, "sendLatenessUs": record.send_lateness_us
            })).collect::<Vec<_>>(),
            "writes": self.writes.iter().map(|(position, record)| serde_json::json!({
                "position": position.value(), "ordinal": record.ordinal,
                "precedingCompletedAfter": record.preceding_after.map(MixCounterSnapshot::value),
                "currentBefore": record.before.value(), "currentAfter": record.after.value(),
                "publicationCheckpointUs": record.publication_checkpoint_us,
                "staleFromFrame": record.stale_from_frame
            })).collect::<Vec<_>>(),
            "zeroRanges": self.zero_ranges(samples)
        })
    }
}

/// Opt-in routing-fixture coordination. Real producers and real-time loss
/// tests retain their autonomous clock. This fixture waits for post-send
/// source readiness and bounds producer lookahead before rendering a chunk.
#[cfg(test)]
#[derive(Default)]
struct MixFixtureGate {
    state: std::sync::Mutex<MixFixtureGateState>,
    changed: std::sync::Condvar,
}

#[cfg(test)]
#[derive(Default)]
struct MixFixtureGateState {
    armed: bool,
    rendered: u64,
    delivered: [u64; 2],
    /// Frames past the rendered chunk every source must also have sent.
    lookahead: u64,
    failure: Option<String>,
}

#[cfg(test)]
impl MixFixtureGate {
    /// A microphone-only fixture with noise reduction on: render also waits
    /// for the model's lookahead, which the bus reads past the chunk.
    fn microphone_with_denoise_lookahead() -> Self {
        Self {
            state: std::sync::Mutex::new(MixFixtureGateState {
                // No system source feeds this fixture; never wait for one.
                delivered: [0, u64::MAX],
                lookahead: crate::microphone_denoise::DELAY_SAMPLES as u64,
                ..Default::default()
            }),
            changed: std::sync::Condvar::new(),
        }
    }

    fn arm(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).armed = true;
        self.changed.notify_all();
    }

    fn wait_for(
        &self,
        stop: &AtomicBool,
        draining: Option<&AtomicBool>,
        ready: impl Fn(&MixFixtureGateState) -> bool,
    ) -> io::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if stop.load(Ordering::Acquire)
                || draining.is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                return Ok(false);
            }
            if let Some(error) = &state.failure {
                return Err(io::Error::other(error.clone()));
            }
            if ready(&state) {
                return Ok(true);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                let error = format!(
                    "routing fixture readiness deadline: rendered={} delivered={:?}",
                    state.rendered, state.delivered
                );
                state.failure = Some(error.clone());
                self.changed.notify_all();
                return Err(io::Error::new(io::ErrorKind::TimedOut, error));
            };
            // The condvar is the readiness signal. This bounded cancellation
            // poll also releases shutdown when an owner stops without sending.
            state = self
                .changed
                .wait_timeout(state, remaining.min(Duration::from_millis(20)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    fn permit_packet(&self, end: u64, stop: &AtomicBool) -> io::Result<bool> {
        // More than the next complete 480-frame chunk, the 960-frame noise
        // reduction lookahead and either fixture's 512/960-frame packet, but
        // far below the production one-second cap.
        self.wait_for(stop, None, |state| {
            state.armed && end <= state.rendered + 4096
        })
    }

    fn delivered(&self, role: SourceRole, end: u64) {
        let index = if role == SourceRole::Microphone { 0 } else { 1 };
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .delivered[index] = end;
        self.changed.notify_all();
    }

    fn before_ingest(
        &self,
        cursor: u64,
        stop: &AtomicBool,
        draining: &AtomicBool,
    ) -> io::Result<()> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .rendered = cursor;
        self.changed.notify_all();
        self.wait_for(stop, Some(draining), |state| {
            state.armed
                && state
                    .delivered
                    .iter()
                    .all(|end| *end >= cursor + CHUNK_FRAMES as u64 + state.lookahead)
        })?;
        Ok(())
    }
}

#[cfg(test)]
struct MixTestObservation {
    epoch: Instant,
    playout: Duration,
    reader: Option<tokio::sync::watch::Receiver<usize>>,
    first: Option<MixCounterSnapshot>,
    last: Option<MixCounterSnapshot>,
    window: Option<(u64, u64)>,
    window_before: Option<MixCounterSnapshot>,
    window_after: Option<MixCounterSnapshot>,
    window_includes_first_ingest: Option<bool>,
    window_frames: u64,
    window_stale_frames: u64,
    completed_chunks: u64,
    boundaries: VecDeque<serde_json::Value>,
    omitted_boundaries: u64,
    delivery: [MixDeliveryObservation; 2],
    trace: Option<MixWindowTrace>,
    fixture_gate: Option<Arc<MixFixtureGate>>,
    /// When the mix went on for the separate files alone.
    main_left: Option<Instant>,
}

#[cfg(test)]
impl MixTestObservation {
    fn new(epoch: Instant, playout: Duration) -> Self {
        Self {
            epoch,
            playout,
            reader: None,
            first: None,
            last: None,
            window: None,
            window_before: None,
            window_after: None,
            window_frames: 0,
            window_includes_first_ingest: None,
            window_stale_frames: 0,
            completed_chunks: 0,
            boundaries: VecDeque::new(),
            omitted_boundaries: 0,
            delivery: Default::default(),
            trace: None,
            fixture_gate: None,
            main_left: None,
        }
    }

    fn delivered(
        &mut self,
        role: SourceRole,
        end: Instant,
        frames: u64,
        device_timestamp_us: u64,
        sent: Instant,
    ) {
        let delivery = &mut self.delivery[match role {
            SourceRole::Microphone => 0,
            SourceRole::System => 1,
        }];
        let end_frame =
            (end.saturating_duration_since(self.epoch).as_secs_f64() * 48_000.0).round() as u64;
        let lateness = sent.saturating_duration_since(end);
        delivery.packets += 1;
        delivery.frames += frames;
        delivery.first_end_frame.get_or_insert(end_frame);
        delivery.last_end_frame = Some(end_frame);
        delivery.max_send_lateness_us = delivery.max_send_lateness_us.max(lateness.as_micros());
        if lateness >= self.playout {
            delivery.late_playout_frames += frames;
        }
        if lateness >= Duration::from_millis(100) {
            delivery.late_100ms_frames += frames;
        }
        if let Some(trace) = &mut self.trace {
            trace.delivered(MixDeliveryRecord {
                role: match role {
                    SourceRole::Microphone => 0,
                    SourceRole::System => 1,
                },
                ordinal: delivery.packets,
                intended_end_frame: end_frame,
                frames,
                device_timestamp_us,
                post_send_us: sent
                    .checked_duration_since(self.epoch)
                    .and_then(|duration| duration.as_micros().try_into().ok()),
                send_lateness_us: lateness.as_micros().try_into().ok(),
            });
        }
    }

    fn completed(
        &mut self,
        before: MixCounterSnapshot,
        after: MixCounterSnapshot,
        stale_from: Option<usize>,
        published: Instant,
    ) {
        self.first.get_or_insert(before);
        let preceding = self.last.unwrap_or(before);
        if let Some((from, to)) = self.window {
            let start = before.cursor.max(from);
            let end = after.cursor.min(to);
            if start < end {
                self.window_includes_first_ingest
                    .get_or_insert(self.last.is_some());
                self.window_before.get_or_insert(preceding);
                self.window_after = Some(after);
                self.window_frames += end - start;
                if let Some(stale) = stale_from {
                    self.window_stale_frames +=
                        end.saturating_sub(start.max(before.cursor + stale as u64));
                }
            }
        }
        if let Some(trace) = &mut self.trace {
            trace.completed(MixWriteRecord {
                ordinal: self.completed_chunks + 1,
                preceding_after: self.last,
                before,
                after,
                publication_checkpoint_us: published
                    .checked_duration_since(self.epoch)
                    .and_then(|duration| duration.as_micros().try_into().ok()),
                stale_from_frame: stale_from.map(|from| before.cursor.saturating_add(from as u64)),
            });
        }
        self.last = Some(after);
        self.completed_chunks += 1;
    }

    fn boundary(&mut self, name: &'static str, shared: &AudioShared) {
        if self.boundaries.len() == 64 {
            self.boundaries.pop_front();
            self.omitted_boundaries += 1;
        }
        let level = |window: LevelWindow| {
            serde_json::json!({
                "samples": window.samples, "peak": window.peak, "sumSquares": window.sum_squares
            })
        };
        self.boundaries.push_back(serde_json::json!({
            "boundary": name, "readerAck": self.reader.as_ref().map(|reader| *reader.borrow()),
            "committedCursor": shared.status.sample_cursor, "counters": shared.status.counters,
            "lastCompletedWrite": self.last.map(MixCounterSnapshot::value),
            "microphoneLevelWindow": level(shared.levels.microphone),
            "systemLevelWindow": level(shared.levels.system),
            "masterLevelWindow": level(shared.levels.master)
        }));
    }

    fn value(&self) -> serde_json::Value {
        let delta = self.window_before.zip(self.window_after).map(|(before, after)| serde_json::json!({
            "microphone": mix_loss_values(after.microphone_losses, before.microphone_losses),
            "system": before.system.zip(after.system).map(|((_, before), (_, after))| mix_loss_values(after, before))
        }));
        serde_json::json!({
            "first": self.first.map(MixCounterSnapshot::value), "last": self.last.map(MixCounterSnapshot::value),
            "requestedWindow": self.window, "windowBefore": self.window_before.map(MixCounterSnapshot::value),
            "windowAfter": self.window_after.map(MixCounterSnapshot::value), "windowLossDelta": delta,
            "observedWindowFrames": self.window_frames, "windowStaleWrittenFrames": self.window_stale_frames,
            "completeWindowWriteCoverage": self.window.is_some_and(|(from, to)| self.window_frames == to - from),
            "counterDeltaIncludesFirstWindowIngest": self.window_includes_first_ingest,
            "counterBoundaryFrameRange": self.window_before.zip(self.window_after).map(|(before, after)| (before.cursor, after.cursor)),
            "counterDeltasCoverCompletedChunksNotIndividualSamples": true,
            "initialIngestMayPrecedeFirstSnapshot": true,
            "individualChunkTimelineRetained": self.trace.is_some(), "completedChunks": self.completed_chunks,
            "boundaries": self.boundaries, "omittedBoundaries": self.omitted_boundaries,
            "deliveryLatenessScope": "entire-observed-producer",
            "individualDeliveryTimelineRetained": self.trace.is_some(), "playoutUs": self.playout.as_micros(),
            "delivery": self.delivery.iter().enumerate().map(|(role, delivery)| serde_json::json!({
                "role": if role == 0 { "microphone" } else { "system" },
                "packets": delivery.packets, "frames": delivery.frames,
                "firstIntendedEndFrame": delivery.first_end_frame, "lastIntendedEndFrame": delivery.last_end_frame,
                "maxSendLatenessUs": delivery.max_send_lateness_us,
                "latePlayoutFrames": delivery.late_playout_frames, "late100msFrames": delivery.late_100ms_frames
            })).collect::<Vec<_>>()
        })
    }
}

fn log_bus_summary(timeline: &AudioTimeline, diagnostics: &BusDiagnostics, outcome: &str) {
    let counters = timeline.counters();
    let losses = timeline.losses();
    let lost = counters
        .dropped_frames
        .saturating_add(losses.discarded_stale)
        .saturating_add(losses.stale_written)
        .saturating_add(losses.began_late);
    let message = format!(
        "Session audio bus {outcome}: cursor={} captured={} generated={} discarded={} \
         (stale={}, before-epoch={}, overlap={}, duplicate={}, behind-cap={}) dropped={} \
         (ahead-of-cap={}, output-behind={}, malformed={}, producer-queue-full={}) \
         stale-written={} began-late={} max-write-stall={}ms max-lateness={}ms",
        counters.captured_frames + counters.generated_frames,
        counters.captured_frames,
        counters.generated_frames,
        counters.discarded_frames,
        losses.discarded_stale,
        losses.discarded_before_epoch,
        losses.discarded_overlap,
        losses.discarded_duplicate,
        losses.discarded_behind_cap,
        counters.dropped_frames,
        losses.dropped_ahead_of_cap,
        losses.dropped_output_behind,
        losses.dropped_malformed,
        losses.producer_queue_full,
        losses.stale_written,
        losses.began_late,
        diagnostics.max_write_stall.as_millis(),
        diagnostics.max_lateness.as_millis(),
    );
    if lost > 0 {
        tracing::warn!("{message}");
    } else {
        tracing::info!("{message}");
    }
}

/// A slowly adjusted device-to-session clock. Hardware rate error is corrected
/// by resampling, never by jumping the session cursor. Arrival jitter is averaged
/// across a bounded 60-second regression window; correction is capped at 0.1%.
struct SourceClock {
    epoch: Instant,
    last_timestamp: Option<u64>,
    device_end: f64,
    mapped_end: f64,
    ratio: f64,
    observations: VecDeque<(f64, f64)>,
    last_observation: f64,
    /// Plan 069 decision 8: a non-negative bus delay, added to every mapped
    /// position. The bus can only delay; the FFmpeg whole-track shift carries
    /// the common part of the offsets.
    delay_frames: u64,
    /// What `delay_frames` glides down to ([`DELAY_GLIDE`]).
    delay_target: u64,
    /// The least a packet's capture time ran ahead of its mapped start in the
    /// current lag window, and the device position that closes the window.
    lag_min: f64,
    lag_window_end: f64,
    /// The longest forward timestamp step spliced rather than played as
    /// silence ([`SYSTEM_SPLICE_FRAMES`] for system audio; 0 keeps every gap).
    splice_frames: f64,
}

/// How long the mapping must stay behind its capture times before it steps.
const LAG_WINDOW_FRAMES: f64 = 24_000.0;
/// How far behind its capture times the mapping may stay for a whole
/// [`LAG_WINDOW_FRAMES`] before it steps forward: beyond capture-time jitter
/// (Pulse stamps carry 20 ms) and far inside the playout delay.
const LAG_STEP_FRAMES: f64 = 1_920.0;
/// A bus delay goes down by one frame in this many: 0.8% faster, a seventh of
/// a semitone, for 8 s when a microphone was 65 ms late.
const DELAY_GLIDE: u64 = 120;

/// Plan 260 L2: ScreenCaptureKit now and then skips one delivery slot and
/// stamps the next 20 ms buffer about 17 ms ahead (seen about a second into
/// a capture, in both apps): played as a gap, that is an 18 ms hole of
/// digital silence inside a steady tone. A forward step of at most one
/// buffer is spliced instead: the next buffer follows the last one, and the
/// mapping's offset from its capture times (well under the playout delay and
/// [`LAG_STEP_FRAMES`]) is slewed by the rate estimate. Longer steps (a real
/// interruption) stay a gap of their own length.
const SYSTEM_SPLICE_FRAMES: f64 = 1_200.0;

impl SourceClock {
    fn new(frame: &AudioFrame, epoch: Instant) -> Self {
        let start = frame
            .captured_at
            .checked_sub(frame.duration())
            .unwrap_or(epoch);
        Self {
            epoch,
            last_timestamp: None,
            device_end: frame.timestamp_micros as f64 * 0.048,
            mapped_end: start.saturating_duration_since(epoch).as_secs_f64() * 48_000.0,
            ratio: 1.0,
            observations: VecDeque::new(),
            last_observation: f64::NEG_INFINITY,
            delay_frames: 0,
            delay_target: 0,
            lag_min: f64::INFINITY,
            lag_window_end: frame.timestamp_micros as f64 * 0.048 + LAG_WINDOW_FRAMES,
            splice_frames: 0.0,
        }
    }

    fn with_splice(mut self, splice_frames: f64) -> Self {
        self.splice_frames = splice_frames;
        self
    }

    fn with_delay(mut self, delay_frames: u64) -> Self {
        self.delay_frames = delay_frames;
        self.delay_target = delay_frames;
        self
    }

    /// Raises the bus delay at once, and lowers it by playing the source a
    /// little faster ([`DELAY_GLIDE`]) until it is there: a step down would
    /// replay time that is already written, or cut sound out.
    fn follow_delay(&mut self, delay_frames: u64) {
        self.delay_frames = self.delay_frames.max(delay_frames);
        self.delay_target = delay_frames;
    }

    fn interval(&mut self, frame: &AudioFrame) -> Option<(u64, usize)> {
        if self
            .last_timestamp
            .is_some_and(|last| frame.timestamp_micros <= last)
        {
            return None;
        }
        self.last_timestamp = Some(frame.timestamp_micros);
        let device_start = frame.timestamp_micros as f64 * 0.048;
        let frames = frame.frame_count() as f64;
        let device_end = device_start + frames;
        let observed_end = frame
            .captured_at
            .saturating_duration_since(self.epoch)
            .as_secs_f64()
            * 48_000.0;
        if device_end - self.last_observation >= 24_000.0 {
            self.last_observation = device_end;
            self.observations.push_back((device_end, observed_end));
            while self.observations.len() > 121 {
                self.observations.pop_front();
            }
            let (first_x, first_y) = *self.observations.front()?;
            if device_end - first_x >= 240_000.0 {
                let count = self.observations.len() as f64;
                let (sx, sy, sxx, sxy) = self.observations.iter().fold(
                    (0.0, 0.0, 0.0, 0.0),
                    |(sx, sy, sxx, sxy), (x, y)| {
                        let x = x - first_x;
                        let y = y - first_y;
                        (sx + x, sy + y, sxx + x * x, sxy + x * y)
                    },
                );
                let slope = ((sxy - sx * sy / count) / (sxx - sx * sx / count)).clamp(0.999, 1.001);
                let predicted_end =
                    first_y + (sy - slope * sx) / count + slope * (device_end - first_x);
                let phase_error =
                    predicted_end - (self.mapped_end + (device_end - self.device_end) * self.ratio);
                let correction = (phase_error / (30.0 * 48_000.0)).clamp(-0.00025, 0.00025);
                let target = (slope + correction).clamp(0.999, 1.001);
                self.ratio += (target - self.ratio) * 0.05;
            }
        }
        // Microsecond timestamps quantize 48kHz positions by at most 0.024
        // frames. Preserve exact continuity at packet boundaries within that
        // tolerance; genuine missing intervals remain silence in the bus.
        let gap = device_start - self.device_end;
        let gap = if gap.abs() < 0.05 || (gap > 0.0 && gap <= self.splice_frames) {
            0.0
        } else {
            gap
        };
        let mut start = self.mapped_end + gap * self.ratio;
        // Retest 153: on a loaded Linux desktop Pulse overruns lose a few
        // milliseconds at a time, each too short to read as a dropout, so the
        // count falls behind the capture clock faster than the rate estimate
        // may follow (0.1%). Unchecked, the mapping drifted past the playout
        // delay, every buffer landed on audio already played, and the
        // microphone went silent for 2 s until the timeline re-anchored. A
        // mapping that stays behind its capture times for half a second steps
        // forward by the least lag it saw: the lost audio becomes a gap of its
        // own length. Only forward: a count ahead of its capture times is
        // slewed by the rate estimate, never replayed.
        self.lag_min = self.lag_min.min(observed_end - frames - start);
        if device_end >= self.lag_window_end {
            if self.lag_min > LAG_STEP_FRAMES {
                start += self.lag_min;
            }
            self.lag_min = f64::INFINITY;
            self.lag_window_end = device_end + LAG_WINDOW_FRAMES;
        }
        self.mapped_end = start + frames * self.ratio;
        self.device_end = device_end;
        let start = start.round().max(0.0) as u64;
        let end = self.mapped_end.round().max(0.0) as u64;
        let delayed_start = start.saturating_add(self.delay_frames);
        let frames = end.saturating_sub(start);
        // The next buffer starts where this one ends, so nothing is cut and
        // nothing is missing.
        let most = (frames / DELAY_GLIDE).max(1).min(frames.saturating_sub(1));
        let glide = (self.delay_frames - self.delay_target).min(most);
        self.delay_frames -= glide;
        Some((delayed_start, (frames - glide) as usize))
    }
}

/// What one second of current, nonzero input produced on a bus mapped against
/// `epoch` (plan 070 regression harness).
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct EpochAudioEvidence {
    pub counters: AudioBusCounters,
    pub dropped_ahead_of_cap: u64,
    /// Output position of the first audible mixed frame, if any.
    pub first_audible_frame: Option<u64>,
    pub audible_frames: u64,
    pub rendered_frames: u64,
}

/// Feeds a second of current audio captured from `started` through the real
/// timeline, clock and system slot, rendering behind a 150 ms playout delay.
#[cfg(test)]
pub(crate) fn test_current_audio_on_epoch(
    epoch: Instant,
    started: Instant,
    packet_frames: usize,
    microphone_enabled: bool,
    system_enabled: bool,
) -> EpochAudioEvidence {
    let mut timeline = AudioTimeline::new();
    let mut clock = None;
    let (mut system, _sender, _failure) = mix_tests::test_slot(0);
    let mut next_frame = 0;
    let mut first_audible_frame = None;
    let mut audible_frames = 0;
    let mut rendered_frames = 0;
    for tick in 0..100 {
        let end_frames = (tick + 1) * CHUNK_FRAMES;
        while next_frame + packet_frames <= end_frames {
            let captured_at =
                started + Duration::from_secs_f64((next_frame + packet_frames) as f64 / 48_000.0);
            let frame = AudioFrame {
                timestamp_micros: next_frame as u64 * 1_000_000 / 48_000,
                captured_within: None,
                captured_at,
                sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
                channels: NATIVE_AUDIO_CHANNELS,
                samples: vec![0.25; packet_frames * 2],
            };
            if microphone_enabled {
                let clock = clock.get_or_insert_with(|| SourceClock::new(&frame, epoch));
                let (start, _) = clock.interval(&frame).unwrap();
                timeline.push(0, start, frame.clone());
            }
            if system_enabled {
                system.place(frame, epoch, captured_at);
            }
            next_frame += packet_frames;
        }
        if tick >= 15 {
            let mic = timeline.render_with_provenance();
            let sys = system.render();
            let mixed = mix_chunk(
                &mic.samples,
                AudioProcessingSettings::default(),
                FoldPlan::one_shot(&mic.samples, 2),
                &sys.samples,
                AudioProcessingSettings::default(),
                None,
                PeakLimiter::default(),
            );
            for (index, frame) in mixed.output.chunks_exact(2).enumerate() {
                if frame.iter().any(|value| *value > 0.1) {
                    first_audible_frame.get_or_insert(rendered_frames + index as u64);
                    audible_frames += 1;
                }
            }
            rendered_frames += CHUNK_FRAMES as u64;
        }
    }
    let mic = timeline.counters();
    let sys = system.timeline.counters();
    EpochAudioEvidence {
        counters: AudioBusCounters {
            captured_frames: mic.captured_frames + sys.captured_frames,
            dropped_frames: mic.dropped_frames + sys.dropped_frames,
            generated_frames: mic.generated_frames + sys.generated_frames,
            discarded_frames: mic.discarded_frames + sys.discarded_frames,
        },
        dropped_ahead_of_cap: timeline.losses().dropped_ahead_of_cap
            + system.timeline.losses().dropped_ahead_of_cap,
        first_audible_frame,
        audible_frames,
        rendered_frames,
    }
}

fn resample_frame(mut frame: AudioFrame, frames: usize) -> AudioFrame {
    let input_frames = frame.frame_count();
    if frames == input_frames || input_frames == 0 {
        return frame;
    }
    let mut samples = Vec::with_capacity(frames * 2);
    for index in 0..frames {
        let position = index as f64 * input_frames as f64 / frames as f64;
        let left = (position.floor() as usize).min(input_frames - 1);
        let right = (left + 1).min(input_frames - 1);
        let fraction = (position - left as f64) as f32;
        for channel in 0..2 {
            let a = frame.samples[left * 2 + channel];
            let b = frame.samples[right * 2 + channel];
            samples.push(a + (b - a) * fraction);
        }
    }
    frame.samples = samples;
    frame
}

struct OutputObservation {
    request: crate::live_source_switch::SourceSwitchParams,
    coordinator: Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
    acknowledgement: Option<tokio::sync::oneshot::Sender<anyhow::Result<AudioCommitReceipt>>>,
}

struct PendingHandoff {
    command: AudioSwitchCommand,
    generation: u64,
    cutover: u64,
    deadline: Instant,
    clock: Option<SourceClock>,
    pcm: AudioTimeline,
    lost: bool,
    old_ramped_down: bool,
    delay_frames: u64,
    room: Option<MicrophoneRoom>,
}

#[derive(Debug, PartialEq, Eq)]
enum HandoffAction {
    Continue,
    RampOld,
    Commit,
    Cancel,
}

fn next_cutover_sample(cursor: u64, elapsed: Duration) -> u64 {
    let wall = (elapsed.as_nanos() * 48_000).div_ceil(1_000_000_000) as u64;
    wall.div_ceil(CHUNK_FRAMES as u64)
        .saturating_mul(CHUNK_FRAMES as u64)
        .max(cursor.saturating_add(CHUNK_FRAMES as u64))
}

impl AudioTimeline {
    fn covers(&self, start: u64, frames: u64) -> bool {
        let end = start.saturating_add(frames);
        let mut covered = start;
        for packet in &self.packets {
            if packet.start > covered {
                return false;
            }
            covered = covered.max(packet.end());
            if covered >= end {
                return true;
            }
        }
        false
    }
}

impl PendingHandoff {
    fn new(
        command: AudioSwitchCommand,
        generation: u64,
        cursor: u64,
        epoch: Instant,
        now: Instant,
    ) -> Self {
        let cutover = next_cutover_sample(cursor, now.saturating_duration_since(epoch));
        let mut pcm = AudioTimeline::new();
        pcm.cursor = cutover;
        pcm.select_generation(generation);
        let deadline = command.admitted_at + HANDOFF_BASE_BUDGET;
        Self {
            command,
            generation,
            cutover,
            deadline,
            clock: None,
            pcm,
            lost: false,
            old_ramped_down: false,
            delay_frames: 0,
            room: None,
        }
    }

    /// A candidate whose buffers are handed over late lands where they still
    /// fit. It must cover the chunk after the one being written
    /// ([`Self::action`]), so the bus reads at least that far ahead of it.
    fn with_room(mut self, room: MicrophoneRoom) -> Self {
        self.room = Some(MicrophoneRoom {
            ahead: room.ahead.max(CHUNK_DURATION),
            ..room
        });
        self
    }

    /// The candidate microphone lands on the same bus delay as the one it
    /// replaces (plan 069 decision 8), so it can cover the cutover only D
    /// plus one playout delay after admission: the deadline extends by both
    /// ([`handoff_budget`]).
    fn with_delay(mut self, delay_frames: u64, playout_delay: Duration) -> Self {
        self.delay_frames = delay_frames;
        self.pcm.ahead_limit = MAX_BUFFERED_FRAMES.saturating_add(delay_frames);
        self.deadline = self.command.admitted_at + handoff_budget(delay_frames, playout_delay);
        self
    }

    /// `now` is read for each buffer once it is here: a device hands buffers
    /// over while this drains them, and against a time read before that, sound
    /// captured since then counts as not yet captured and is thrown away.
    fn poll(
        &mut self,
        epoch: Instant,
        now: impl Fn() -> Instant,
        settings: &AudioProcessingSettingsHandle,
    ) {
        let Some(candidate) = self.command.candidate.as_ref() else {
            return;
        };
        let Some(receiver) = candidate.receiver.as_ref() else {
            return;
        };
        loop {
            match receiver.try_recv() {
                Ok(mut frame) => {
                    if !valid_fresh_frame(&frame, now()) {
                        self.pcm.counters.discarded_frames += frame.frame_count() as u64;
                        continue;
                    }
                    let delay_frames = self.room.map_or(self.delay_frames, |room| {
                        room.delay_frames_for(candidate.stats.hand_over_age())
                    });
                    let clock = self.clock.get_or_insert_with(|| {
                        SourceClock::new(&frame, epoch).with_delay(delay_frames)
                    });
                    clock.follow_delay(delay_frames);
                    let Some((start, frames)) = clock.interval(&frame) else {
                        self.pcm.counters.discarded_frames += frame.frame_count() as u64;
                        continue;
                    };
                    settings.silence_muted(&mut frame);
                    // The timeline floor removes every sample before cutover,
                    // including straddling blocks and fractional clock mapping.
                    self.pcm
                        .push(self.generation, start, resample_frame(frame, frames));
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.lost = true;
                    break;
                }
            }
        }
    }

    fn ready(&self) -> bool {
        self.command.candidate.is_none()
            || (!self.lost && self.pcm.covers(self.cutover, CHUNK_FRAMES as u64))
    }

    fn action(&mut self, cursor: u64, now: Instant, stopping: bool) -> HandoffAction {
        if stopping
            || self.command.cancelled.load(Ordering::Acquire)
            || self.lost
            || now >= self.deadline
        {
            return HandoffAction::Cancel;
        }
        if cursor == self.cutover {
            return if self.old_ramped_down && self.ready() {
                HandoffAction::Commit
            } else {
                HandoffAction::Cancel
            };
        }
        if cursor + CHUNK_FRAMES as u64 == self.cutover {
            if self.ready() {
                return HandoffAction::RampOld;
            }
            // A target arriving after this decision cannot skip the old ramp.
            // Move both the boundary and candidate floor by one whole chunk.
            self.cutover += CHUNK_FRAMES as u64;
            self.pcm.cursor = self.cutover;
            self.pcm.discard_before(self.cutover);
        }
        HandoffAction::Continue
    }
}

fn ramp_through_zero(samples: &mut [f32], ramp_in: bool) {
    let frames = samples.len() / 2;
    let length = 240.min(frames);
    for index in 0..length {
        let (frame, gain) = if ramp_in {
            (index, index as f32 / length as f32)
        } else {
            (
                frames - length + index,
                (length - index - 1) as f32 / length as f32,
            )
        };
        samples[frame * 2] *= gain;
        samples[frame * 2 + 1] *= gain;
    }
}

/// Per-frame enable envelope of a mixed source (plan 069 decision 2). A source
/// joins with a 5 ms ramp from zero that starts at its first captured frame,
/// so a startup burst never clicks in, and leaves with a 5 ms ramp to zero at
/// the chunk boundary after a detach or a loss. Integer steps keep both ends
/// exact: the steady state multiplies by exactly 1.0.
#[derive(Debug, Clone, Copy, Default)]
struct EnableRamp {
    level: u16,
    joined: bool,
    closing: bool,
}
impl EnableRamp {
    fn apply(&mut self, samples: &mut [f32], captured: &[bool]) {
        for (frame, captured) in samples.chunks_exact_mut(2).zip(captured) {
            let gain = if self.closing {
                self.level = self.level.saturating_sub(1);
                f32::from(self.level) / f32::from(RAMP_FRAMES)
            } else if self.joined || *captured {
                self.joined = true;
                let gain = f32::from(self.level) / f32::from(RAMP_FRAMES);
                self.level = (self.level + 1).min(RAMP_FRAMES);
                gain
            } else {
                0.0
            };
            frame[0] *= gain;
            frame[1] *= gain;
        }
    }
    fn closed(&self) -> bool {
        self.closing && self.level == 0
    }
}

/// Stereo-linked peak limiter on the session output (plan 069 decision 7,
/// every path since plan 200 A2): -1 dBFS ceiling, instant attack (no
/// look-ahead, so it adds no latency), and a one-pole release with a 50 ms
/// time constant. Unity gain is exact, so an idle limiter is a no-op: a
/// microphone that stays under the ceiling is written byte for byte.
#[derive(Debug, Clone, Copy)]
struct PeakLimiter {
    gain: f32,
}
impl Default for PeakLimiter {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}
impl PeakLimiter {
    /// Unity gain. The bus no longer branches on it (plan 200 A2: the
    /// limiter runs on every path); tests read it.
    #[cfg(test)]
    fn idle(&self) -> bool {
        self.gain >= 1.0
    }
    /// Limits `samples` in place. `clipped` marks every sample whose input
    /// magnitude was above the ceiling: the samples the limiter had to pull
    /// under it (`audioMixClippedSamples` on `diagnostics.stats`).
    fn process(&mut self, samples: &mut [f32], clipped: &mut [bool]) {
        let release = (1.0 - (-1.0 / LIMITER_RELEASE_FRAMES).exp()) as f32;
        for (frame, clipped) in samples.chunks_exact_mut(2).zip(clipped.chunks_exact_mut(2)) {
            clipped[0] = frame[0].abs() > LIMITER_CEILING;
            clipped[1] = frame[1].abs() > LIMITER_CEILING;
            if self.gain < 1.0 {
                self.gain += (1.0 - self.gain) * release;
                // f32 cannot creep closer than this to unity (the step drops
                // below one ulp); the final 0.001 dB jump is inaudible.
                if 1.0 - self.gain < 1.0e-4 {
                    self.gain = 1.0;
                }
            }
            let peak = frame[0].abs().max(frame[1].abs());
            if peak * self.gain > LIMITER_CEILING {
                self.gain = LIMITER_CEILING / peak;
            }
            if self.gain < 1.0 {
                frame[0] *= self.gain;
                frame[1] *= self.gain;
            }
        }
    }
}

/// One mixed chunk, computed from raw PCM and the current controls.
#[cfg(test)]
struct MixedSamples {
    output: Vec<f32>,
    microphone: Vec<f32>,
    system: Vec<f32>,
    clipped: Vec<bool>,
    limiter: PeakLimiter,
}

/// [`mix_chunk_into`] into fresh buffers, for tests that read one mix.
#[cfg(test)]
fn mix_chunk(
    microphone_raw: &[f32],
    microphone: AudioProcessingSettings,
    fold: FoldPlan,
    system_raw: &[f32],
    system: AudioProcessingSettings,
    sounds: Option<&[f32]>,
    limiter: PeakLimiter,
) -> MixedSamples {
    let mut scratch = MixScratch::default();
    let limiter = mix_chunk_into(
        &mut scratch,
        microphone_raw,
        microphone,
        fold,
        system_raw,
        system,
        sounds,
        limiter,
    );
    MixedSamples {
        output: scratch.output,
        microphone: scratch.microphone,
        system: scratch.system,
        clipped: scratch.clipped,
        limiter,
    }
}

/// The buffers of one mix attempt (PERF-04): the bus keeps one and every
/// attempt replaces all of their contents, so a warmed scratch mixes without
/// allocating and nothing carries over from an earlier attempt or chunk.
#[derive(Default)]
struct MixScratch {
    /// The folded, gained microphone before the full-scale clamp.
    unclamped: Vec<f32>,
    /// The limited sum.
    output: Vec<f32>,
    /// The clamped microphone ingredient.
    microphone: Vec<f32>,
    /// The gained system contribution.
    system: Vec<f32>,
    /// Per sample: the limiter pulled it under the ceiling.
    clipped: Vec<bool>,
}

/// The mix (plan 069 decisions 3, 5, 7): the microphone keeps the
/// microphone-only path's fold, gain and mute (`fold` is the chunk's
/// [`FoldPlan`], plan 200 A1); system audio keeps its stereo image and takes
/// its own gain only; the soundboard (plan 189) is already at its gain and
/// joins only while a sound plays, so the sum is unchanged without one; the
/// sum passes the limiter. Plan 200 A2: the sum takes the microphone before
/// the full-scale clamp, so the limiter (not the clamp) holds a hot mic; the
/// microphone ingredient (taps, meter) stays clamped as before. The result is
/// in `scratch`; the limiter after the chunk is returned.
#[allow(clippy::too_many_arguments)]
fn mix_chunk_into(
    scratch: &mut MixScratch,
    microphone_raw: &[f32],
    microphone: AudioProcessingSettings,
    fold: FoldPlan,
    system_raw: &[f32],
    system: AudioProcessingSettings,
    sounds: Option<&[f32]>,
    mut limiter: PeakLimiter,
) -> PeakLimiter {
    let MixScratch {
        unclamped,
        output,
        microphone: microphone_samples,
        system: system_samples,
        clipped,
    } = scratch;
    fold_interleaved_f32_into(microphone_raw, 2, microphone, fold, false, unclamped);
    microphone_samples.clear();
    microphone_samples.extend(unclamped.iter().map(|sample| sample.clamp(-1.0, 1.0)));
    let system_gain = if system.muted {
        0.0
    } else {
        crate::audio::db_to_gain(system.gain_db)
    };
    system_samples.clear();
    system_samples.extend(system_raw.iter().map(|sample| sample * system_gain));
    output.clear();
    output.extend(
        unclamped
            .iter()
            .zip(system_samples.iter())
            .map(|(microphone, system)| microphone + system),
    );
    if let Some(sounds) = sounds {
        for (output, sound) in output.iter_mut().zip(sounds) {
            *output += sound;
        }
    }
    clipped.clear();
    clipped.resize(output.len(), false);
    limiter.process(output, clipped);
    limiter
}

/// Plan 069 decision 8: each source's offset `o_s` (ms, positive delays) is
/// split into one FFmpeg whole-track shift `min(o_mic, o_sys)`, fixed at
/// session start, and a non-negative bus delay `o_s - min` per source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOffsetSplit {
    pub track_shift_ms: i32,
    pub microphone_delay_frames: u64,
    pub system_delay_frames: u64,
}
pub fn split_sync_offsets(microphone_offset_ms: i32, system_offset_ms: i32) -> SyncOffsetSplit {
    let shift = microphone_offset_ms.min(system_offset_ms);
    let frames = |offset: i32| {
        (i64::from(offset) - i64::from(shift)) as u64 * u64::from(NATIVE_AUDIO_SAMPLE_RATE) / 1_000
    };
    SyncOffsetSplit {
        track_shift_ms: shift,
        microphone_delay_frames: frames(microphone_offset_ms),
        system_delay_frames: frames(system_offset_ms),
    }
}

/// Bus timing and mix configuration fixed at session start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionAudioOptions {
    /// [`PLAYOUT_DELAY`] by default; [`SYSTEM_AUDIO_PLAYOUT_DELAY`] on every
    /// session of a platform that supports system audio (decision 13).
    pub playout_delay: Duration,
    /// Non-negative bus delays from [`split_sync_offsets`] (decision 8).
    pub microphone_delay_frames: u64,
    pub system_delay_frames: u64,
    /// Initial system-audio level; live changes use
    /// [`SystemAudioHandle::set_gain_db`].
    pub system_gain_db: f32,
    /// Plan 076: pause system audio when it carries the stream back into
    /// itself. Live changes use [`SystemAudioHandle::set_echo_guard`].
    pub echo_guard: bool,
}
impl Default for SessionAudioOptions {
    fn default() -> Self {
        Self {
            playout_delay: PLAYOUT_DELAY,
            microphone_delay_frames: 0,
            system_delay_frames: 0,
            system_gain_db: crate::protocol::SYSTEM_AUDIO_GAIN_DB_DEFAULT,
            echo_guard: true,
        }
    }
}

/// A prepared system-audio producer: its capture runs on a dedicated owner
/// thread and holds the one system pool permit until it closes. Attach it
/// with [`SystemAudioHandle::attach`]; dropping it closes the capture.
pub struct SystemAudioProducer {
    producer: ManagedProducer,
    failure: Option<ProducerFailure>,
}
impl std::fmt::Debug for SystemAudioProducer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SystemAudioProducer")
            .field("device_id", &self.producer.device_id)
            .field("device_name", &self.producer.device_name)
            .finish_non_exhaustive()
    }
}
impl SystemAudioProducer {
    pub fn device_name(&self) -> &str {
        &self.producer.device_name
    }
}

async fn prepare_system_audio_in(
    open: impl FnOnce() -> anyhow::Result<ProducerSource> + Send + 'static,
    cancelled: Arc<AtomicBool>,
    count: Arc<AtomicU64>,
) -> anyhow::Result<SystemAudioProducer> {
    let failure_slot: Arc<std::sync::Mutex<Option<ProducerFailure>>> = Arc::default();
    let captured_failure = failure_slot.clone();
    // No readiness wait: a system source may legitimately deliver nothing
    // while nothing plays (Windows loopback). It joins the mix at its first
    // buffer instead (decision 12).
    let producer = prepare_producer_in(
        SourceRole::System,
        move || {
            let source = open()?;
            *captured_failure.lock().unwrap_or_else(|p| p.into_inner()) = source.failure.clone();
            Ok(source)
        },
        cancelled,
        count,
        spawn_system_owner,
        |_| {},
        None,
    )
    .await?;
    let failure = failure_slot
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    Ok(SystemAudioProducer { producer, failure })
}

/// Live system-audio state for Diagnostics (`systemAudio*` and
/// `audioMixClippedSamples` on `diagnostics.stats`).
#[derive(Debug, Clone, PartialEq)]
pub struct SystemAudioObservation {
    /// A system slot is in the mix (including before its first buffer).
    pub attached: bool,
    pub device_name: Option<String>,
    /// Bus sample at which the attached slot joined.
    pub cutover_sample: Option<u64>,
    /// Post-gain system peak of the latest chunk (0..=1).
    pub live_peak: f32,
    pub session_peak: f32,
    pub captured_frames: u64,
    pub generated_frames: u64,
    pub dropped_frames: u64,
    /// Mixed samples the limiter had to pull under its -1 dBFS ceiling.
    pub mix_clipped_samples: u64,
}

/// The bus paused system audio because it carried the stream back into
/// itself (plan 076): the microphone returned `lag_ms` later. The slot left
/// the mix; turning System audio on again resumes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAudioEchoPause {
    pub lag_ms: u32,
    pub at_sample: u64,
}

/// System audio placed again after a timeline loss (plan 076). The slot never
/// left the mix; `gap_ms` of it was silence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAudioRecovery {
    pub gap_ms: u64,
    pub at_sample: u64,
}

/// A system source the platform reported lost mid-session. The bus ramped it
/// out and keeps running on the microphone. A timeline loss (plan 076) is
/// reported the same way, but its slot stays in the mix and re-anchors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAudioLoss {
    pub device_name: String,
    pub kind: SourceLossReason,
    pub reason: String,
    pub at_sample: u64,
}

#[derive(Debug, Default)]
struct SystemShared {
    attached: bool,
    device_name: Option<String>,
    cutover_sample: Option<u64>,
    losses: VecDeque<SystemAudioLoss>,
    recoveries: VecDeque<SystemAudioRecovery>,
    echo_pauses: VecDeque<SystemAudioEchoPause>,
}

enum SystemCommand {
    Attach {
        producer: SystemAudioProducer,
        acknowledgement: tokio::sync::oneshot::Sender<anyhow::Result<u64>>,
    },
    Detach {
        acknowledgement: tokio::sync::oneshot::Sender<anyhow::Result<Option<u64>>>,
    },
}
fn refuse_system_command(command: SystemCommand, reason: &str) {
    match command {
        SystemCommand::Attach {
            producer,
            acknowledgement,
        } => {
            let _ = acknowledgement.send(Err(anyhow::anyhow!("{reason}")));
            // The capture closes on its own owner thread.
            drop(producer);
        }
        SystemCommand::Detach { acknowledgement } => {
            let _ = acknowledgement.send(Ok(None));
        }
    }
}

/// Plan 189: a soundboard voice entering the bus. The PCM is decoded and
/// levelled at import; the gain is `levelDb + volumeDb` as linear gain, and
/// the board level is applied per chunk from [`SoundboardHandle`].
pub struct SoundVoiceStart {
    /// The player's key for this voice; a stop names it.
    pub key: u64,
    /// Interleaved stereo s16 at 48 kHz.
    pub pcm: Arc<[i16]>,
    pub gain: f32,
    pub looping: bool,
}

/// Where a pressed sound went (plan 189).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundPlacement {
    /// Into the mix from `sample`. `late` when the press arrived after its
    /// sample had passed (an output stall) and the voice starts at the
    /// cursor instead.
    OnAir { sample: u64, late: bool },
    /// Not mixed: the press came before the epoch, during a drain, or after
    /// the stop. Only the monitor plays it.
    MonitorOnly,
}

enum SoundCommand {
    Start {
        voice: SoundVoiceStart,
        /// The instant the backend received the press: the voice starts at
        /// `(received_at - epoch) * 48000`.
        received_at: Instant,
        acknowledgement: tokio::sync::oneshot::Sender<SoundPlacement>,
    },
    /// One voice, or every voice without a key.
    Stop { key: Option<u64> },
}

fn refuse_sound_command(command: SoundCommand) {
    if let SoundCommand::Start {
        acknowledgement, ..
    } = command
    {
        let _ = acknowledgement.send(SoundPlacement::MonitorOnly);
    }
}

/// A press the bus does not place within this is monitor only: the bus
/// visits its commands every chunk, so this only trips on a stalled bus.
const SOUND_START_DEADLINE: Duration = Duration::from_secs(1);

/// Controls the session's soundboard voices (plan 189). Cloneable; every
/// call is non-blocking or bounded. Shaped like [`SystemAudioHandle`].
#[derive(Clone)]
pub struct SoundboardHandle {
    commands: mpsc::SyncSender<SoundCommand>,
    /// The board level in dB (`f32` bits), re-read by the bus every chunk.
    volume_db: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    draining: Arc<AtomicBool>,
}
impl SoundboardHandle {
    /// Starts a voice at the bus sample of `received_at`. Resolves at the
    /// next chunk boundary with where the voice went; a stopping or draining
    /// bus, or one that does not answer, places nothing.
    pub async fn start(&self, voice: SoundVoiceStart, received_at: Instant) -> SoundPlacement {
        if self.stop.load(Ordering::Acquire) || self.draining.load(Ordering::Acquire) {
            return SoundPlacement::MonitorOnly;
        }
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        if self
            .commands
            .try_send(SoundCommand::Start {
                voice,
                received_at,
                acknowledgement,
            })
            .is_err()
        {
            return SoundPlacement::MonitorOnly;
        }
        match tokio::time::timeout(SOUND_START_DEADLINE, receipt).await {
            Ok(Ok(placement)) => placement,
            Ok(Err(_)) | Err(_) => SoundPlacement::MonitorOnly,
        }
    }

    /// Ramps one voice (or every voice) to zero over 5 ms from the next
    /// chunk boundary. Never waits; a bus that is gone has no voices.
    pub fn stop(&self, key: Option<u64>) {
        let _ = self.commands.try_send(SoundCommand::Stop { key });
    }

    /// The board level from Sources, applied to every voice from the next
    /// chunk (ramped across it).
    pub fn set_volume_db(&self, volume_db: f32) {
        self.volume_db.store(volume_db.to_bits(), Ordering::Release);
    }

    /// Plan 268: a handle that answers `OnAir` and hands each start's
    /// instant, PCM length, gain and loop flag to the test, and each stop's
    /// key as `None` instants.
    #[cfg(test)]
    pub(crate) fn test_capturing_bus() -> (Self, mpsc::Receiver<TestCapturedSound>) {
        let (commands, rx) = mpsc::sync_channel(16);
        let (captured_tx, captured) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(command) = rx.recv() {
                match command {
                    SoundCommand::Start {
                        voice,
                        received_at,
                        acknowledgement,
                    } => {
                        let _ = captured_tx.send(TestCapturedSound::Start {
                            key: voice.key,
                            received_at,
                            samples: voice.pcm.len(),
                            gain: voice.gain,
                            looping: voice.looping,
                        });
                        let _ = acknowledgement.send(SoundPlacement::OnAir {
                            sample: 0,
                            late: false,
                        });
                    }
                    SoundCommand::Stop { key } => {
                        let _ = captured_tx.send(TestCapturedSound::Stop { key });
                    }
                }
            }
        });
        (
            Self {
                commands,
                volume_db: Arc::new(AtomicU32::new(0f32.to_bits())),
                stop: Arc::new(AtomicBool::new(false)),
                draining: Arc::new(AtomicBool::new(false)),
            },
            captured,
        )
    }

    /// A handle that answers `OnAir` and counts `start` calls. Used to prove
    /// a replay-only session (no `session_started`) never mixes a press.
    #[cfg(test)]
    pub(crate) fn test_recording_bus() -> (Self, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::Ordering;
        let starts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (commands, rx) = mpsc::sync_channel(16);
        let counted = starts.clone();
        std::thread::spawn(move || {
            while let Ok(command) = rx.recv() {
                match command {
                    SoundCommand::Start {
                        acknowledgement, ..
                    } => {
                        counted.fetch_add(1, Ordering::SeqCst);
                        let _ = acknowledgement.send(SoundPlacement::OnAir {
                            sample: 0,
                            late: false,
                        });
                    }
                    SoundCommand::Stop { .. } => {}
                }
            }
        });
        (
            Self {
                commands,
                volume_db: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0f32.to_bits())),
                stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                draining: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            starts,
        )
    }
}

/// Plan 268: what [`SoundboardHandle::test_capturing_bus`] saw.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TestCapturedSound {
    Start {
        key: u64,
        received_at: Instant,
        samples: usize,
        gain: f32,
        looping: bool,
    },
    Stop {
        key: Option<u64>,
    },
}

/// Applies queued sound commands at a chunk boundary (`cursor` is the next
/// sample the bus renders). Before the epoch, or once the bus stops or
/// drains, every start is monitor only.
fn accept_sound_commands(
    commands: &mpsc::Receiver<SoundCommand>,
    voices: &mut SoundVoices,
    cursor: u64,
    epoch: Option<Instant>,
    stop: &AtomicBool,
    draining: &AtomicBool,
) {
    while let Ok(command) = commands.try_recv() {
        match command {
            SoundCommand::Start {
                voice,
                received_at,
                acknowledgement,
            } => {
                let placement = match epoch {
                    Some(epoch)
                        if !stop.load(Ordering::Acquire)
                            && !draining.load(Ordering::Acquire)
                            && received_at >= epoch =>
                    {
                        let press = (received_at.duration_since(epoch).as_nanos()
                            * u128::from(NATIVE_AUDIO_SAMPLE_RATE)
                            / 1_000_000_000) as u64;
                        let sample = voices.start(
                            VoiceStart {
                                key: voice.key,
                                pcm: voice.pcm,
                                start_sample: press,
                                gain: voice.gain,
                                looping: voice.looping,
                            },
                            cursor,
                        );
                        SoundPlacement::OnAir {
                            sample,
                            late: sample != press,
                        }
                    }
                    _ => SoundPlacement::MonitorOnly,
                };
                let _ = acknowledgement.send(placement);
            }
            SoundCommand::Stop { key: Some(key) } => {
                voices.stop(key);
            }
            SoundCommand::Stop { key: None } => voices.stop_all(),
        }
    }
}

/// Only an explicit acknowledgement lets a caller observe an attach. A caller
/// that gave up waiting is refused rather than attached behind its back.
const SYSTEM_ATTACH_DEADLINE: Duration = WRITE_DEADLINE;
const SYSTEM_ATTACH_DRAINING: &str =
    "Session audio is draining after Stop; system audio was not attached.";

/// Controls the session's system-audio slot. Cloneable; every call is
/// non-blocking or bounded.
#[derive(Clone)]
pub struct SystemAudioHandle {
    commands: mpsc::SyncSender<SystemCommand>,
    shared: Arc<std::sync::Mutex<AudioShared>>,
    settings: AudioProcessingSettingsHandle,
    count: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    draining: Arc<AtomicBool>,
    echo_guard: Arc<AtomicBool>,
}
impl SystemAudioHandle {
    /// Opens a system-audio capture on its own owner thread, inside the
    /// system pool (limit 1). `open` builds the source with
    /// [`ProducerSource::system`]. Microphone admission never waits on it.
    pub async fn prepare(
        &self,
        open: impl FnOnce() -> anyhow::Result<ProducerSource> + Send + 'static,
        cancelled: Arc<AtomicBool>,
    ) -> anyhow::Result<SystemAudioProducer> {
        prepare_system_audio_in(open, cancelled, self.count.clone()).await
    }

    /// Adds the producer to the mix at the next chunk boundary and returns
    /// that bus sample. The slot renders silence until its first buffer, then
    /// ramps in over 5 ms. Refused (and the producer closed) when the session
    /// is stopping or silently draining, a system slot is already attached,
    /// or the bus does not acknowledge within 5 s.
    pub async fn attach(&self, producer: SystemAudioProducer) -> anyhow::Result<u64> {
        if self.stop.load(Ordering::Acquire) {
            anyhow::bail!("Session audio is stopping; system audio was not attached.");
        }
        if self.draining.load(Ordering::Acquire) {
            anyhow::bail!(SYSTEM_ATTACH_DRAINING);
        }
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        self.commands
            .try_send(SystemCommand::Attach {
                producer,
                acknowledgement,
            })
            .map_err(|_| {
                anyhow::anyhow!(
                    "The session audio writer is unavailable or already changing system audio."
                )
            })?;
        match tokio::time::timeout(SYSTEM_ATTACH_DEADLINE, receipt).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => anyhow::bail!("Session audio stopped before attaching system audio."),
            Err(_) => anyhow::bail!(
                "Session audio did not acknowledge system audio within 5s; it was not attached."
            ),
        }
    }

    /// Ramps the system slot to zero over 5 ms from the next chunk boundary,
    /// then closes its capture. Returns the boundary sample, or `None` when no
    /// system slot was attached (idempotent).
    pub async fn detach(&self) -> anyhow::Result<Option<u64>> {
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        match self
            .commands
            .try_send(SystemCommand::Detach { acknowledgement })
        {
            Ok(()) => {}
            // A stopped bus has nothing attached.
            Err(mpsc::TrySendError::Disconnected(_)) => return Ok(None),
            Err(mpsc::TrySendError::Full(_)) => {
                anyhow::bail!("Session audio is already changing system audio; retry.")
            }
        }
        match tokio::time::timeout(SYSTEM_ATTACH_DEADLINE, receipt).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Ok(None),
            Err(_) => anyhow::bail!("Session audio did not acknowledge the system audio detach."),
        }
    }

    /// Live level change, applied at the next write attempt (same latency as
    /// the microphone gain). Clamped to the shared -24..=+12 dB range.
    pub fn set_gain_db(&self, gain_db: f32) {
        self.settings.update(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: crate::protocol::clamp_system_audio_gain_db(gain_db),
            muted: false,
        });
    }

    pub fn observation(&self) -> SystemAudioObservation {
        let shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        let stats = &shared.system_stats;
        SystemAudioObservation {
            attached: shared.system.attached,
            device_name: shared.system.device_name.clone(),
            cutover_sample: shared.system.cutover_sample,
            live_peak: stats.live_peak(),
            session_peak: stats.session_peak(),
            captured_frames: stats.captured_frames(),
            generated_frames: stats.generated_frames(),
            dropped_frames: stats.dropped_frames(),
            mix_clipped_samples: shared.mix_clipped_samples,
        }
    }

    /// One `system-audio-lost` event per loss (S4 emits the health event).
    pub fn claim_loss(&self) -> Option<SystemAudioLoss> {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .system
            .losses
            .pop_front()
    }

    /// Plan 076: whether a detected loop pauses system audio. Off, a loop is
    /// only logged.
    pub fn set_echo_guard(&self, enabled: bool) {
        self.echo_guard.store(enabled, Ordering::Release);
    }

    /// One `system-audio-echo-paused` event per pause.
    pub fn claim_echo_pause(&self) -> Option<SystemAudioEchoPause> {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .system
            .echo_pauses
            .pop_front()
    }

    /// One `system-audio-recovered` event per timeline loss that ended.
    pub fn claim_recovery(&self) -> Option<SystemAudioRecovery> {
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .system
            .recoveries
            .pop_front()
    }

    /// System producers this session owns (open, attached or closing).
    #[cfg(test)]
    pub fn owned_producer_count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }
}

enum SlotExit {
    Detach {
        cutover_sample: u64,
        acknowledgement: tokio::sync::oneshot::Sender<anyhow::Result<Option<u64>>>,
    },
    Lost {
        cutover_sample: u64,
        kind: SourceLossReason,
        reason: String,
    },
    /// A silent drain ended capture: a deliberate stop, never a loss.
    Drained { cutover_sample: u64 },
    /// The echo guard paused it: it carried the stream back into itself.
    EchoPaused { cutover_sample: u64, lag_ms: u32 },
}

/// A mixed source beside the microphone. It has its own timeline, clock,
/// bus delay and enable ramp; its gain handle is shared with
/// [`SystemAudioHandle`]. The microphone keeps the pre-existing hot-swap state
/// machine in `run_bus_owned`; both render one chunk per bus chunk, in
/// lockstep on the same cursor.
struct SourceSlot {
    role: SourceRole,
    producer: ManagedProducer,
    early: EarlySound,
    receiver: mpsc::Receiver<AudioFrame>,
    failure: Option<ProducerFailure>,
    previous_producer_drops: u64,
    timeline: AudioTimeline,
    clock: Option<SourceClock>,
    delay_frames: u64,
    ramp: EnableRamp,
    accounted: AudioBusCounters,
    exit: Option<SlotExit>,
    /// The bus's playout delay: where the cursor would be by the wall clock.
    playout_delay: Duration,
    /// Set by the bus before every ingest pass (plan 076): the output is in
    /// a stall episode, so a buffer on time by the wall clock is not refused
    /// by this source's fault.
    output_behind: bool,
    /// Set with `output_behind`: how far past the ahead limit on-time capture
    /// may wait ([`OutputStall::backlog_frames`]).
    backlog_frames: u64,
    /// Set with `output_behind` ([`Placement::late_start`]).
    late_start: bool,
    /// The longest hole between two buffers that is closed rather than played
    /// as silence ([`SYSTEM_SPLICE_FRAMES`]).
    splice_frames: f64,
    /// Arrival of the first buffer in the current run of buffers that placed
    /// no sample (and were not excused by a stalled output); `None` once one
    /// did.
    unplayable_since: Option<Instant>,
    last_placed: Instant,
    /// That run lasted [`SYSTEM_UNPLAYABLE_LOSS_AFTER`]: reported once, then
    /// re-anchored until a buffer places again (plan 076). Never an exit.
    fault: TimelineFault,
}

/// What one ingest pass of a mixed source observed (plan 076).
#[derive(Debug, Clone, PartialEq, Eq)]
enum SlotHealth {
    Healthy,
    /// The platform reported a failure or the stream ended: the slot leaves.
    Stopped(String),
    /// Buffers kept arriving but none could be placed. Reported once; the
    /// slot stays in the mix and re-anchors.
    TimelineLost(String),
    /// The first placed buffer after a timeline loss.
    Recovered {
        gap: Duration,
    },
}

/// What [`SourceSlot::place`] did with one buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceOutcome {
    Placed,
    /// Refused ahead of a cursor that fell behind the wall clock, while the
    /// buffer itself was on time.
    OnTime,
    Refused,
}

impl SourceSlot {
    fn new(
        role: SourceRole,
        producer: SystemAudioProducer,
        cursor: u64,
        delay_frames: u64,
        playout_delay: Duration,
    ) -> Self {
        let SystemAudioProducer {
            mut producer,
            failure,
        } = producer;
        // A producer without a receiver is already over; it reads as lost.
        let receiver = producer
            .receiver
            .take()
            .unwrap_or_else(|| mpsc::channel().1);
        let previous_producer_drops = producer.stats.dropped_frames();
        let mut timeline = AudioTimeline::new().with_delay_headroom(delay_frames);
        timeline.cursor = cursor;
        timeline.select_generation(0);
        Self {
            role,
            producer,
            early: EarlySound::default(),
            receiver,
            failure,
            previous_producer_drops,
            timeline,
            clock: None,
            delay_frames,
            ramp: EnableRamp::default(),
            accounted: AudioBusCounters::default(),
            exit: None,
            playout_delay,
            output_behind: false,
            backlog_frames: 0,
            late_start: false,
            splice_frames: match role {
                SourceRole::System => SYSTEM_SPLICE_FRAMES,
                SourceRole::Microphone => 0.0,
            },
            unplayable_since: None,
            last_placed: Instant::now(),
            fault: TimelineFault::default(),
        }
    }

    /// A sleep was cut from the take ([`SessionEpoch`]): starts over from the
    /// next buffer's capture time. The capture thread hands over all it slept
    /// through at once, more than its queue takes, so buffers are missing from
    /// then on. Closing those holes would play everything after them early.
    fn restart_after_sleep(&mut self) {
        self.clock = None;
        self.splice_frames = 0.0;
    }

    /// Drains every pending frame into the slot timeline: stale and pre-epoch
    /// frames are discarded, and a first burst whose early frames already lie
    /// behind the cursor is trimmed as overlap, never queued late. Returns the
    /// reason once the platform reported a failure, the stream ended, or (once
    /// per fault) buffers kept arriving that could not be placed for
    /// [`SYSTEM_UNPLAYABLE_LOSS_AFTER`]. Silence, including no buffers at all,
    /// is never loss (decision 11).
    #[cfg(test)]
    fn ingest(&mut self, epoch: Instant) -> Option<String> {
        self.ingest_at(epoch, Instant::now())
    }

    /// [`Self::ingest`] with every drained buffer arriving at `now`.
    #[cfg(test)]
    fn ingest_at(&mut self, epoch: Instant, now: Instant) -> Option<String> {
        match self.ingest_health_at(epoch, now) {
            SlotHealth::Stopped(reason) | SlotHealth::TimelineLost(reason) => Some(reason),
            SlotHealth::Healthy | SlotHealth::Recovered { .. } => None,
        }
    }

    fn ingest_health(&mut self, epoch: Instant) -> SlotHealth {
        self.ingest_health_at(epoch, Instant::now())
    }

    /// [`Self::ingest`], keeping what happened: a stopped capture (EOF and
    /// platform failure are sticky, so every pass sees them), or the edges of
    /// a timeline loss and its recovery (each reported once).
    fn ingest_health_at(&mut self, epoch: Instant, now: Instant) -> SlotHealth {
        let mut disconnected = false;
        let mut newly_lost = false;
        loop {
            match self.early.next(&self.receiver) {
                Ok(frame) => match self.place(frame, epoch, now) {
                    PlaceOutcome::Placed => {
                        self.unplayable_since = None;
                        self.last_placed = now;
                    }
                    PlaceOutcome::OnTime => self.unplayable_since = None,
                    PlaceOutcome::Refused => {
                        let since = *self.unplayable_since.get_or_insert(now);
                        if now.saturating_duration_since(since) >= SYSTEM_UNPLAYABLE_LOSS_AFTER {
                            newly_lost |= self.fault.begin(now, self.last_placed);
                        }
                    }
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        let failure = self
            .failure
            .as_ref()
            .and_then(|failure| failure.lock().unwrap_or_else(|p| p.into_inner()).clone());
        if let Some(reason) = failure {
            return SlotHealth::Stopped(reason);
        }
        if disconnected {
            return SlotHealth::Stopped(format!("{} stopped delivering audio.", self.role.label()));
        }
        if self.fault.reanchor_due(now) {
            // The next buffer maps from its capture time, as at session start.
            self.clock = None;
            tracing::warn!(
                "{} timeline re-anchored: its buffers keep arriving but none could be placed.",
                self.role.label()
            );
        }
        if newly_lost {
            // Buffers kept arriving; the timeline refused every one.
            return SlotHealth::TimelineLost(format!(
                "{} timestamps drifted out of range; no buffer could be placed for {}s.",
                self.role.label(),
                SYSTEM_UNPLAYABLE_LOSS_AFTER.as_secs()
            ));
        }
        match self.fault.recovered(self.last_placed) {
            Some(gap) => SlotHealth::Recovered { gap },
            None => SlotHealth::Healthy,
        }
    }

    /// Places one buffer and says whether any of its samples reached the mix.
    fn place(&mut self, frame: AudioFrame, epoch: Instant, now: Instant) -> PlaceOutcome {
        let fresh = match self.role {
            SourceRole::System => valid_system_frame(&frame, now),
            SourceRole::Microphone => valid_fresh_frame(&frame, now),
        };
        if !fresh {
            let frames = frame.frame_count() as u64;
            self.timeline.counters.discarded_frames += frames;
            self.timeline.losses.discarded_stale += frames;
            if frame.captured_at <= now {
                let end = wall_cursor_at(frame.captured_at, epoch, Duration::ZERO);
                let start = (end + self.delay_frames).saturating_sub(frames);
                self.timeline.note_lost(start, frames);
                if self.late_start && valid_frame_shape(&frame) {
                    self.timeline
                        .note_began_late(frame.captured_at, frames, epoch);
                }
            }
            return PlaceOutcome::Refused;
        }
        let trimmed = crate::audio::trim_audio_frame_before_epoch(frame, epoch);
        self.timeline.counters.discarded_frames += trimmed.discarded_frames;
        self.timeline.losses.discarded_before_epoch += trimmed.discarded_frames;
        let Some(frame) = trimmed.frame else {
            return PlaceOutcome::Refused;
        };
        let delay_frames = self.delay_frames;
        let splice_frames = self.splice_frames;
        let clock = self.clock.get_or_insert_with(|| {
            SourceClock::new(&frame, epoch)
                .with_delay(delay_frames)
                .with_splice(splice_frames)
        });
        let Some((start, frames)) = clock.interval(&frame) else {
            let frames = frame.frame_count() as u64;
            self.timeline.counters.discarded_frames += frames;
            self.timeline.losses.discarded_duplicate += frames;
            return PlaceOutcome::Refused;
        };
        let captured_at = frame.captured_at;
        let wall_cursor = wall_cursor_at(now, epoch, self.playout_delay);
        let backlog = Backlog {
            wall_cursor,
            frames: self.backlog_frames,
        };
        match self
            .timeline
            .push_outcome_at(0, start, resample_frame(frame, frames), backlog)
        {
            PushOutcome::Placed => PlaceOutcome::Placed,
            PushOutcome::AheadOfCap { end, frames } => {
                if self.output_behind
                    && self
                        .timeline
                        .on_time_by_wall_clock(end, frames, wall_cursor)
                {
                    PlaceOutcome::OnTime
                } else {
                    if self.late_start {
                        self.timeline.note_began_late(captured_at, frames, epoch);
                    }
                    PlaceOutcome::Refused
                }
            }
            PushOutcome::Rejected => PlaceOutcome::Refused,
        }
    }

    fn account_producer_drops(&mut self) {
        let drops = self.producer.stats.dropped_frames();
        let new_drops = drops.saturating_sub(self.previous_producer_drops);
        self.timeline.counters.dropped_frames += new_drops;
        self.timeline.losses.producer_queue_full += new_drops;
        self.previous_producer_drops = drops;
    }

    fn begin_exit(&mut self, exit: SlotExit) {
        self.ramp.closing = true;
        self.exit = Some(exit);
    }

    fn render(&mut self) -> RenderedPcm {
        let mut raw = self.timeline.render_with_provenance();
        self.ramp.apply(&mut raw.samples, &raw.captured);
        raw
    }
}

/// Applies queued system commands at a chunk boundary (`cursor` is the next
/// sample the bus renders). A slot that is ramping out finishes first.
fn accept_system_commands(
    commands: &mpsc::Receiver<SystemCommand>,
    system: &mut Option<SourceSlot>,
    cursor: u64,
    timing: BusTiming,
    stop: &AtomicBool,
    draining: &AtomicBool,
    shared: &std::sync::Mutex<AudioShared>,
) {
    while system.as_ref().is_none_or(|slot| slot.exit.is_none()) {
        let Ok(command) = commands.try_recv() else {
            return;
        };
        match command {
            SystemCommand::Attach {
                producer,
                acknowledgement,
            } => {
                if stop.load(Ordering::Acquire) {
                    refuse_system_command(
                        SystemCommand::Attach {
                            producer,
                            acknowledgement,
                        },
                        "Session audio is stopping; system audio was not attached.",
                    );
                    continue;
                }
                if draining.load(Ordering::Acquire) {
                    refuse_system_command(
                        SystemCommand::Attach {
                            producer,
                            acknowledgement,
                        },
                        SYSTEM_ATTACH_DRAINING,
                    );
                    continue;
                }
                if system.is_some() {
                    refuse_system_command(
                        SystemCommand::Attach {
                            producer,
                            acknowledgement,
                        },
                        "System audio is already attached to this session.",
                    );
                    continue;
                }
                if acknowledgement.is_closed() {
                    continue;
                }
                let device_name = producer.device_name().to_string();
                let slot = SourceSlot::new(
                    SourceRole::System,
                    producer,
                    cursor,
                    timing.system_delay_frames,
                    timing.playout_delay,
                );
                // Publish before acknowledging, so a caller that sees Ok sees
                // the attached state; withdraw if the caller already left.
                let publish = |attached: bool| {
                    let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                    shared.system.attached = attached;
                    shared.system.device_name = attached.then(|| device_name.clone());
                    shared.system.cutover_sample = attached.then_some(cursor);
                };
                publish(true);
                if acknowledgement.send(Ok(cursor)).is_err() {
                    publish(false);
                    continue;
                }
                *system = Some(slot);
            }
            SystemCommand::Detach { acknowledgement } => match system.as_mut() {
                Some(slot) => slot.begin_exit(SlotExit::Detach {
                    cutover_sample: cursor,
                    acknowledgement,
                }),
                None => {
                    let _ = acknowledgement.send(Ok(None));
                }
            },
        }
    }
}

/// Retires a system slot. Its close ticket goes to `system_retired`, never
/// the microphone's list: a microphone release waits on every microphone
/// ticket, and must never wait on (or fail because of) a closing system
/// capture (PR #477 review; decision 11).
fn retire_system_slot(
    slot: SourceSlot,
    shared: &std::sync::Mutex<AudioShared>,
    system_stats: &AudioCaptureStats,
    system_retired: &mut Vec<CompletionTicket>,
    diagnostics: &BusDiagnostics,
) {
    let SourceSlot {
        producer,
        timeline,
        exit,
        ..
    } = slot;
    log_bus_summary(&timeline, diagnostics, "system source retired");
    let device_name = producer.device_name.clone();
    system_retired.push(producer.retire());
    system_stats.record_live_peak(0.0);
    {
        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
        shared.system.attached = false;
        shared.system.device_name = None;
        shared.system.cutover_sample = None;
        if let Some(SlotExit::Lost {
            cutover_sample,
            kind,
            reason,
        }) = &exit
        {
            shared.system.losses.push_back(SystemAudioLoss {
                device_name,
                kind: *kind,
                reason: reason.clone(),
                at_sample: *cutover_sample,
            });
        }
    }
    if let Some(SlotExit::EchoPaused {
        cutover_sample,
        lag_ms,
    }) = &exit
    {
        tracing::warn!(
            "System audio left the mix at sample {cutover_sample}: it carried the stream back {lag_ms} ms later."
        );
        shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .system
            .echo_pauses
            .push_back(SystemAudioEchoPause {
                lag_ms: *lag_ms,
                at_sample: *cutover_sample,
            });
    }
    if let Some(SlotExit::Drained { cutover_sample }) = &exit {
        tracing::info!(
            "System audio left the mix for the silent drain at sample {cutover_sample}."
        );
    }
    if let Some(SlotExit::Detach {
        cutover_sample,
        acknowledgement,
    }) = exit
    {
        let _ = acknowledgement.send(Ok(Some(cutover_sample)));
    }
}

/// A stopping bus keeps writing until its cursor reaches the stop instant
/// (PR #477 review). The cursor trails the wall clock by the playout delay,
/// so exiting on the stop flag would drop the last 50 ms (150 ms with system
/// audio) of captured audio and FFmpeg would pad that tail with silence.
/// Chunks still owed are flushed once their audio has had
/// [`STOP_DRAIN_ARRIVAL`] to arrive, not at their paced time, and the whole
/// drain is bounded by [`STOP_DRAIN_MARGIN`] past the playout delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StopDrain {
    /// The bus sample at the stop instant.
    target: u64,
    /// Owed chunks render from here on without pacing.
    flush_at: Instant,
    /// Past this the drain gives up and the bus exits at once.
    deadline: Instant,
}
/// Covers a microphone callback (about 11 ms) and a system buffer's 22 to
/// 52 ms delivery lag (S0).
const STOP_DRAIN_ARRIVAL: Duration = Duration::from_millis(60);
const STOP_DRAIN_MARGIN: Duration = Duration::from_millis(100);
impl StopDrain {
    fn new(stop_at: Instant, epoch: Instant, playout_delay: Duration) -> Self {
        let target = (stop_at.saturating_duration_since(epoch).as_nanos()
            * u128::from(NATIVE_AUDIO_SAMPLE_RATE))
        .div_ceil(1_000_000_000) as u64;
        Self {
            target,
            flush_at: stop_at + STOP_DRAIN_ARRIVAL.min(playout_delay),
            deadline: stop_at + playout_delay + STOP_DRAIN_MARGIN,
        }
    }
    fn at(stop_requested_at: &OnceLock<Instant>, epoch: Instant, playout_delay: Duration) -> Self {
        Self::new(
            stop_requested_at
                .get()
                .copied()
                .unwrap_or_else(Instant::now),
            epoch,
            playout_delay,
        )
    }
    fn done(&self, cursor: u64, now: Instant) -> bool {
        cursor >= self.target || now >= self.deadline
    }

    /// Plan 257 S1 (Linux): a cursor that trails the stop instant by a stall
    /// still owes FFmpeg the capture queued for it ([`OUTPUT_BACKLOG_FRAMES`]).
    /// FFmpeg reads it only as fast as it drains its own below-realtime video
    /// backlog (ogre at load 20: 10 s owed took longer than 10 s), so the drain
    /// gets the whole [`STOP_BACKLOG_DRAIN_MAX`] and still ends the moment the
    /// cursor reaches the stop instant. Exiting at the usual deadline cut the
    /// audio FIFO short and the file's tail became padded silence. A cursor
    /// that kept pace (owing less than a stall) and a bus that keeps no
    /// backlog keep the usual deadline.
    fn with_backlog(mut self, cursor_at_stop: u64) -> Self {
        if OUTPUT_BACKLOG_FRAMES == 0
            || self.target.saturating_sub(cursor_at_stop) < OUTPUT_STALL_START_FRAMES
        {
            return self;
        }
        self.deadline += STOP_BACKLOG_DRAIN_MAX;
        self
    }

    /// Separate source recordings: the ISO muxers trim the common negative
    /// track shift, so the bus also owes the system samples already captured
    /// but delayed by that shift. They are in hand and flush unpaced, but a
    /// second of them is about 100 more chunks for the FIFO reader to take.
    /// The deadline grows by the same span: with the usual one, a busy machine
    /// ran out of time part way through and cut the end off those files. Never
    /// by more than [`STOP_DELAYED_TAIL_MAX`], so Stop stays bounded.
    fn with_delayed_tail(mut self, delay_frames: u64) -> Self {
        self.target = self.target.saturating_add(delay_frames);
        self.deadline += Duration::from_nanos(
            delay_frames.saturating_mul(1_000_000_000) / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
        )
        .min(STOP_DELAYED_TAIL_MAX);
        self
    }
}
/// Bounds [`StopDrain::with_delayed_tail`]: the widest sync offset, 1000 ms.
const STOP_DELAYED_TAIL_MAX: Duration = Duration::from_secs(1);
/// Bounds [`StopDrain::with_backlog`], inside the recording's quit grace for an
/// FFmpeg that keeps advancing (`STOP_TERM_DRAIN_MAX`, 18 s).
pub(crate) const STOP_BACKLOG_DRAIN_MAX: Duration = Duration::from_secs(15);

// Stereo PCM after this source-clock boundary would be future capture, not
// buffered pre-Stop content. Keep the corrected tail truthful while flushing.
fn silence_after_source_boundary(samples: &mut [f32], start: u64, end: u64) {
    let keep = end
        .saturating_sub(start)
        .saturating_mul(2)
        .min(samples.len() as u64) as usize;
    samples[keep..].fill(0.0);
}

/// Where the bus writes.
enum BusOutput {
    /// The main recording's pipe.
    Main(crate::fifo::WriteEnd),
    /// The main recording has its end; the bus goes on only for the separate
    /// files, which are not behind this.
    SeparateFilesOnly,
}

impl Write for BusOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Main(file) => file.write(bytes),
            Self::SeparateFilesOnly => Ok(bytes.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The rest of the sound for separate source recordings. The main recording
/// can have its end before the mix reaches Stop: its FFmpeg left as soon as it
/// had enough, or the [`StopDrain`] ran out of time. Its pipe is closed at that
/// moment, as without separate files, and none of what follows counts as
/// written to it. The bus goes on, unpaced once [`StopDrain::flush_at`] has
/// passed, until the Camera and Screen files have their sound up to Stop too.
struct SeparateRest {
    taps: Arc<crate::source_audio_tap::SourceAudioTaps>,
    /// How the bus ended for the main recording.
    main_end: io::Result<()>,
    begun: Instant,
    from: u64,
    dropped_before: u64,
}

/// Rendering the rest takes milliseconds; this only stops a computer that can't
/// even do that. Linux may owe the capture of a long stall
/// ([`OUTPUT_BACKLOG_FRAMES`]).
const SEPARATE_REST_MAX: Duration = if OUTPUT_BACKLOG_FRAMES == 0 {
    Duration::from_millis(500)
} else {
    Duration::from_secs(2)
};

impl SeparateRest {
    /// `None` when no separate file waits for sound.
    fn begin(
        shared: &std::sync::Mutex<AudioShared>,
        main_end: io::Result<()>,
        from: u64,
    ) -> Result<Self, io::Result<()>> {
        let shared = shared.lock().unwrap_or_else(|p| p.into_inner());
        let taps = shared.source_taps.clone();
        let Some(taps) = taps.filter(|taps| taps.any_open()) else {
            return Err(main_end);
        };
        #[cfg(test)]
        if let Some(observation) = &shared.mix_observation {
            observation.lock().unwrap().main_left = Some(Instant::now());
        }
        drop(shared);
        Ok(Self {
            dropped_before: taps.dropped_chunks(),
            taps,
            main_end,
            begun: Instant::now(),
            from,
        })
    }

    fn over(&self) -> bool {
        self.begun.elapsed() >= SEPARATE_REST_MAX || !self.taps.any_open()
    }

    fn log(&self, cursor: u64, target: u64) {
        let ms = |frames: u64| frames * 1_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE);
        tracing::info!(
            main_end = %match &self.main_end {
                Ok(()) => "its time after Stop ran out".to_string(),
                Err(error) => error.to_string(),
            },
            only_separate_ms = ms(cursor.saturating_sub(self.from)),
            not_reached_ms = ms(target.saturating_sub(cursor)),
            took_ms = self.begun.elapsed().as_millis() as u64,
            dropped_chunks = self.taps.dropped_chunks() - self.dropped_before,
            "The main recording had its sound; the separate files got the rest up to Stop."
        );
    }
}

/// One rendered chunk, ready to be written.
struct BusChunk<'a> {
    microphone: &'a [f32],
    settings: &'a AudioProcessingSettingsHandle,
    /// The microphone is noise reduced and has its gain.
    prepared: bool,
    fold: FoldPlan,
    /// `Some` whenever more than the microphone plays.
    system: Option<&'a [f32]>,
    system_settings: &'a AudioProcessingSettingsHandle,
    sounds: Option<&'a [f32]>,
    limiter: PeakLimiter,
    /// [`OutputStall::chunk_kept_for`].
    kept_for: Duration,
}

impl BusChunk<'_> {
    fn write(
        &self,
        scratch: &mut WriterScratch,
        output: &mut BusOutput,
        stop: &AtomicBool,
        draining: &AtomicBool,
        wait: impl FnMut(),
    ) -> io::Result<ChunkOutcome> {
        // Only a pipe can be late: with no main file a chunk is never stale.
        let still = matches!(output, BusOutput::SeparateFilesOnly).then(Instant::now);
        let now = || still.unwrap_or_else(Instant::now);
        if let Some(system) = self.system {
            write_prepared_mixed_chunk_into(
                scratch,
                output,
                self.microphone,
                self.settings,
                self.prepared,
                self.fold,
                system,
                self.system_settings,
                self.sounds,
                self.limiter,
                self.kept_for,
                stop,
                draining,
                now,
                wait,
            )
            .map(ChunkOutcome::Mixed)
        } else {
            write_prepared_chunk_into(
                scratch,
                output,
                self.microphone,
                self.settings,
                self.prepared,
                self.fold,
                self.limiter,
                self.kept_for,
                stop,
                draining,
                now,
                wait,
            )
            .map(ChunkOutcome::Microphone)
        }
    }

    /// The chunk as the separate files get it when the main file could not take
    /// it whole. A silent drain and a mute still silence it.
    fn write_for_separate_files(
        &self,
        scratch: &mut WriterScratch,
        draining: &AtomicBool,
    ) -> io::Result<ChunkOutcome> {
        let output = &mut BusOutput::SeparateFilesOnly;
        self.write(scratch, output, &AtomicBool::new(false), draining, || {})
    }
}

#[derive(Debug, Clone, Copy)]
struct BusTiming {
    playout_delay: Duration,
    microphone_delay_frames: u64,
    system_delay_frames: u64,
}

struct BusContext<'a> {
    settings: &'a AudioProcessingSettingsHandle,
    system_settings: &'a AudioProcessingSettingsHandle,
    stop: &'a AtomicBool,
    stop_requested_at: &'a OnceLock<Instant>,
    draining: &'a AtomicBool,
    source_stall_timeout: Duration,
    timing: BusTiming,
    shared: &'a std::sync::Mutex<AudioShared>,
    /// Plan 076: a detected loop pauses system audio.
    echo_guard: &'a AtomicBool,
    /// Plan 189: the soundboard's presses and its board level.
    sound_commands: &'a mpsc::Receiver<SoundCommand>,
    sound_volume_db: &'a AtomicU32,
}

fn run_bus(
    mut producer: Option<ManagedProducer>,
    path: &std::path::Path,
    video_epoch: Option<Arc<SessionEpoch>>,
    commands: mpsc::Receiver<AudioSwitchCommand>,
    system_commands: mpsc::Receiver<SystemCommand>,
    context: BusContext<'_>,
) -> io::Result<()> {
    let mut retired = Vec::new();
    let mut system_retired = Vec::new();
    let shared = context.shared;
    let sound_commands = context.sound_commands;
    // Held here, not in the loop, so it outlives every exit of the loop (a
    // killed FFmpeg ends it with a write error) and can travel with a carried
    // microphone (#1068).
    let mut receiver = producer
        .as_mut()
        .and_then(|producer| producer.receiver.take());
    let result = run_bus_owned(
        &mut producer,
        &mut receiver,
        path,
        video_epoch,
        commands,
        &system_commands,
        context,
        &mut retired,
        &mut system_retired,
    );
    // Early exits (stop before the epoch, a failed transport) drop an
    // attached slot, which closes its capture; never report it attached.
    {
        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
        shared.system.attached = false;
        shared.system.device_name = None;
        shared.system.cutover_sample = None;
    }
    // An attach that raced stop (or a failed transport) is refused, never
    // left queued; its capture closes on its own owner thread.
    while let Ok(command) = system_commands.try_recv() {
        refuse_system_command(
            command,
            "Session audio stopped before attaching system audio.",
        );
    }
    drop(system_commands);
    // Plan 189: a press that raced the end of the bus is monitor only.
    while let Ok(command) = sound_commands.try_recv() {
        refuse_sound_command(command);
    }
    if let Some(producer) = producer
        && let Some(producer) = carry_microphone(producer, receiver.take(), shared)
    {
        retired.push(producer.retire());
    }
    // An offer the bus could not take up (the microphone already left on its
    // retire list, or never matched) must not outlive it.
    shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .microphone_handover = None;
    for completion in retired {
        if matches!(
            completion.closed.try_recv(),
            Ok(ProducerCompletion::Panicked)
        ) {
            tracing::warn!("Microphone owner terminated unexpectedly during close.");
        }
    }
    for completion in system_retired {
        if matches!(
            completion.closed.try_recv(),
            Ok(ProducerCompletion::Panicked)
        ) {
            tracing::warn!("System audio owner terminated unexpectedly during close.");
        }
    }
    result
}

fn cancel_drain_observation(observe: &mut Option<OutputObservation>) {
    if let Some(mut observation) = observe.take()
        && let Some(acknowledgement) = observation.acknowledgement.take()
    {
        let _ = acknowledgement.send(Err(anyhow::anyhow!(
            "Session audio is draining after Stop."
        )));
    }
}

/// Retires a microphone owner: it closes on its own thread and holds its
/// pool slot until then. Its receipt goes to `retiring`, so the next switch
/// waits for it, and to the bus's retired list.
fn retire_microphone(
    owner: ManagedProducer,
    retiring: &mut Vec<(String, tokio::sync::watch::Receiver<ProducerCompletion>)>,
    retired: &mut Vec<CompletionTicket>,
) {
    let id = owner.device_id.clone();
    let completion = owner.retire();
    retiring.push((id, completion.state.clone()));
    retired.push(completion);
}

fn retire_draining_sources(
    producer: &mut Option<ManagedProducer>,
    receiver: &mut Option<mpsc::Receiver<AudioFrame>>,
    pending: &mut Option<PendingHandoff>,
    commands: &mpsc::Receiver<AudioSwitchCommand>,
    shared: &std::sync::Mutex<AudioShared>,
    retired: &mut Vec<CompletionTicket>,
) {
    let mut retire = |owner: ManagedProducer| {
        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
        retire_microphone(owner, &mut shared.retiring, retired);
    };
    // A silent drain ends capture here; a carried microphone (#1068) leaves
    // with its receiver for the next session instead.
    if let Some(owner) = producer.take()
        && let Some(owner) = carry_microphone(owner, receiver.take(), shared)
    {
        retire(owner);
    }
    *receiver = None;
    let mut cancel = |mut command: AudioSwitchCommand| {
        if let Some(owner) = command.candidate.take() {
            retire(owner);
        }
        let _ = command.acknowledgement.send(Err(anyhow::anyhow!(
            "Session audio is draining after Stop."
        )));
    };
    if let Some(handoff) = pending.take() {
        cancel(handoff.command);
    }
    while let Ok(command) = commands.try_recv() {
        cancel(command);
    }
    shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .owner_present = false;
}

/// A sleep was cut from the take ([`SessionEpoch`]): both sources start over
/// from their next buffer's capture time.
fn restart_after_sleep(microphone: &mut Option<SourceClock>, system: &mut Option<SourceSlot>) {
    *microphone = None;
    if let Some(slot) = system.as_mut() {
        slot.restart_after_sleep();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_bus_owned(
    producer: &mut Option<ManagedProducer>,
    receiver: &mut Option<mpsc::Receiver<AudioFrame>>,
    path: &std::path::Path,
    video_epoch: Option<Arc<SessionEpoch>>,
    commands: mpsc::Receiver<AudioSwitchCommand>,
    system_commands: &mpsc::Receiver<SystemCommand>,
    context: BusContext<'_>,
    retired: &mut Vec<CompletionTicket>,
    system_retired: &mut Vec<CompletionTicket>,
) -> io::Result<()> {
    let BusContext {
        settings,
        system_settings,
        stop,
        stop_requested_at,
        draining,
        source_stall_timeout,
        timing,
        shared,
        echo_guard,
        sound_commands,
        sound_volume_db,
    } = context;
    let playout_delay = timing.playout_delay;
    // Plan 069: the system slot. With no slot attached, a chunk takes the
    // microphone-only write path. Plan 200 A2: the limiter runs on both paths
    // and carries its state across them.
    let mut system: Option<SourceSlot> = None;
    let mut limiter = PeakLimiter::default();
    // PERF-04: the writer's buffers, reused by every chunk (and a mixed
    // chunk's zero system input while only the soundboard plays).
    let mut writer = WriterScratch::default();
    // The same for a chunk the separate files get in another shape.
    let mut separate_writer = WriterScratch::default();
    let mut silence = Vec::new();
    // Plan 200 A1: the microphone fold's level detector, across chunks.
    let mut voice_fold = VoiceFold::default();
    // Plan 189: the soundboard's voices. Idle, they render nothing and the
    // chunk takes the same microphone-only path.
    let mut sound_voices = SoundVoices::new();
    // Issue 1064: digital silence from a live microphone, across chunks, and
    // what WASAPI hears of the same microphone (Windows), per generation.
    let mut silence_watchdog = MicrophoneSilenceWatchdog::default();
    let mut microphone_reference = None;
    let system_stats = shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .system_stats
        .clone();
    let mut producer_stats = producer.as_ref().map(|producer| producer.stats.clone());
    let mut stats = shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .stats
        .clone();
    let mut output = BusOutput::Main(crate::fifo::open_audio_writer(
        path,
        stop,
        Duration::from_millis(5),
        "Session audio stopped before the reader opened",
    )?);
    let mut early = EarlySound::default();
    let wait_started = Instant::now();
    let epoch = match video_epoch.as_ref() {
        Some(epoch) => loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            if let Some(epoch) = epoch.get() {
                break *epoch;
            }
            if wait_started.elapsed() >= EPOCH_DEADLINE {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Video epoch did not arrive",
                ));
            }
            if let Some(receiver) = receiver.as_ref() {
                early.keep(receiver, Instant::now());
            }
            accept_system_commands(
                system_commands,
                &mut system,
                0,
                timing,
                stop,
                draining,
                shared,
            );
            // A press before the epoch is monitor only (plan 189).
            accept_sound_commands(sound_commands, &mut sound_voices, 0, None, stop, draining);
            if let Some(slot) = system.as_mut() {
                slot.early.keep(&slot.receiver, Instant::now());
            }
            thread::sleep(Duration::from_millis(2));
        },
        None => Instant::now(),
    };
    if let Some(slot) = system.as_mut() {
        slot.timeline.losses.began_late += slot.early.start_at(epoch);
    }
    // Fixture producers may publish only after the bus has left the loop
    // that waits for the epoch. Publishing the epoch alone does not
    // acknowledge that transition to a concurrently scheduled producer.
    #[cfg(test)]
    {
        let gate = shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .mix_fixture_gate
            .clone();
        if let Some(gate) = gate {
            gate.arm();
        }
    }
    let mut totals = shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .totals
        .clone();
    totals.reset_recording_window();
    stats.reset_recording_window();
    system_stats.reset_recording_window();
    if receiver.is_none() {
        stats.mark_silent();
    }
    let mut timeline = AudioTimeline::new().with_delay_headroom(timing.microphone_delay_frames);
    timeline.select_generation(0);
    timeline.losses.began_late += early.start_at(epoch);
    let mut generation = 0;
    let mut microphone_denoise = MicrophoneDenoiseTimeline::new();
    let mut pending: Option<PendingHandoff> = None;
    let mut observe: Option<OutputObservation> = None;
    // Moves past every sleep that is cut from this take ([`SessionEpoch`]), so
    // what comes after it follows what came before it.
    let epoch = std::cell::Cell::new(epoch);
    let mut sleeps_cut = 0;
    let mut cut_sleep = move |now: Instant, epoch: &std::cell::Cell<Instant>| {
        let Some(take) = video_epoch.as_ref() else {
            return false;
        };
        take.look(now);
        let before = sleeps_cut;
        while let Some(slept) = take.cut(sleeps_cut) {
            epoch.set(epoch.get() + slept);
            sleeps_cut += 1;
        }
        sleeps_cut != before
    };
    let mut activity = SourceActivity::new(Instant::now());
    let mut watch = BusWatch::new(Instant::now());
    let mut microphone_fault = TimelineFault::default();
    let began = Instant::now();
    let mut stall = OutputStall::begin(began, wall_cursor_at(began, epoch.get(), playout_delay));
    if stall.episode.is_some() {
        tracing::warn!(
            late_ms = began.saturating_duration_since(epoch.get()).as_millis() as u64,
            "Session audio began late; what was captured since the recording's start is written first."
        );
    }
    let mut retired_system = RetiredSystem::default();
    // Plan 076: the microphone's band envelope, and the system slot's while
    // one mixes, feed the loop detector.
    let mut echo = crate::echo_guard::EchoWatch::default();
    let mut echo_slot = false;
    let mut echo_logged = false;
    let mut clock = None;
    let mut accounted = AudioBusCounters::default();
    let mut diagnostics = BusDiagnostics::default();
    let mut previous_producer_drops = producer_stats
        .as_ref()
        .map_or(0, |stats| stats.dropped_frames());
    // Writes stop on this, not on `stop`: a stopping bus drains first.
    let write_stop = AtomicBool::new(false);
    let mut drain: Option<StopDrain> = None;
    // Where the cursor stood when this bus first saw Stop (plan 257 S1).
    let cursor_at_stop = std::cell::Cell::new(None);
    let stop_drain = |at_stop: u64| {
        let drain =
            StopDrain::at(stop_requested_at, epoch.get(), playout_delay).with_backlog(at_stop);
        let separate_sources = shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .source_taps
            .is_some();
        if separate_sources {
            drain.with_delayed_tail(timing.system_delay_frames)
        } else {
            drain
        }
    };
    let mut separate_rest: Option<SeparateRest> = None;
    let mut system_lost = LostSound::default();
    // What each source has captured by Stop, on the bus.
    let note_stop = |microphone: &mut AudioTimeline, system: Option<&mut SourceSlot>| {
        let end = StopDrain::at(stop_requested_at, epoch.get(), playout_delay).target;
        microphone.stop_at(end.saturating_add(timing.microphone_delay_frames));
        if let Some(slot) = system {
            slot.timeline
                .stop_at(end.saturating_add(timing.system_delay_frames));
        }
    };
    let microphone_room = || {
        MicrophoneRoom::new(
            playout_delay,
            timing.microphone_delay_frames,
            settings.load().noise_suppression
                == crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
        )
    };
    let hand_over_age = |stats: &Option<Arc<AudioCaptureStats>>| {
        stats
            .as_ref()
            .map_or(Duration::ZERO, |stats| stats.hand_over_age())
    };
    // The microphone's delay as last seen, to log it when it rises.
    let mut logged_delay = timing.microphone_delay_frames;
    loop {
        // A test stands in for this computer pausing the whole backend.
        #[cfg(test)]
        {
            let pause = {
                let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                match shared.bus_pause_fixture {
                    Some((at, _)) if timeline.cursor() >= at => shared.bus_pause_fixture.take(),
                    _ => None,
                }
            };
            if let Some((_, pause)) = pause {
                thread::sleep(pause);
            }
        }
        // Before anything below places a sound, a handoff or Stop in time.
        let mut slept = cut_sleep(Instant::now(), &epoch);
        if slept {
            restart_after_sleep(&mut clock, &mut system);
        }
        if stop.load(Ordering::Acquire) {
            let at_stop = *cursor_at_stop.get().get_or_insert(timeline.cursor());
            cursor_at_stop.set(Some(at_stop));
            let drain = drain.get_or_insert_with(|| stop_drain(at_stop));
            note_stop(&mut timeline, system.as_mut());
            let cursor = timeline.cursor();
            if let Some(rest) = separate_rest.as_ref() {
                if cursor >= drain.target || rest.over() {
                    break;
                }
            } else if drain.done(cursor, Instant::now()) {
                if cursor >= drain.target {
                    break;
                }
                let Ok(rest) = SeparateRest::begin(shared, Ok(()), cursor) else {
                    break;
                };
                // The main recording ends here, with its last word on stalls.
                if let Some(report) = stall.finish(
                    Instant::now(),
                    BusWritten::so_far(&timeline, system.as_ref(), retired_system),
                ) {
                    publish_output_stall(shared, report);
                }
                log_bus_summary(&timeline, &diagnostics, "stopped");
                output = BusOutput::SeparateFilesOnly;
                separate_rest = Some(rest);
                observe = None;
                (stats, totals) = Default::default();
            }
        }
        if draining.load(Ordering::Acquire) {
            // Silent drain: capture ends now, the timed pipe keeps writing
            // silence. The microphone retires on its list; a system slot
            // ramps out and retires on its own list at the chunk end, so a
            // closing system capture never blocks the microphone path. Stop
            // afterwards runs the bounded drain above over this silence.
            retire_draining_sources(producer, receiver, &mut pending, &commands, shared, retired);
            *receiver = None;
            producer_stats = None;
            timeline.select_generation(generation);
            cancel_drain_observation(&mut observe);
            if let Some(slot) = system.as_mut()
                && slot.exit.is_none()
            {
                slot.begin_exit(SlotExit::Drained {
                    cutover_sample: timeline.cursor(),
                });
            }
            // Every voice ends with the capture (plan 189).
            sound_voices.stop_all();
        }
        accept_system_commands(
            system_commands,
            &mut system,
            timeline.cursor(),
            timing,
            stop,
            draining,
            shared,
        );
        accept_sound_commands(
            sound_commands,
            &mut sound_voices,
            timeline.cursor(),
            Some(epoch.get()),
            stop,
            draining,
        );
        if !draining.load(Ordering::Acquire)
            && pending.is_none()
            && let Ok(command) = commands.try_recv()
        {
            pending = Some(
                PendingHandoff::new(
                    command,
                    generation + 1,
                    timeline.cursor(),
                    epoch.get(),
                    Instant::now(),
                )
                .with_delay(timing.microphone_delay_frames, playout_delay)
                .with_room(microphone_room()),
            );
        }
        if let Some(pending) = pending.as_mut() {
            pending.poll(epoch.get(), Instant::now, settings);
        }
        if let Some(stats) = producer_stats.as_ref() {
            let drops = stats.dropped_frames();
            let new_drops = drops.saturating_sub(previous_producer_drops);
            timeline.counters.dropped_frames += new_drops;
            timeline.losses.producer_queue_full += new_drops;
            previous_producer_drops = drops;
        }
        #[cfg(test)]
        {
            let gate = shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .mix_fixture_gate
                .clone();
            if let Some(gate) = gate {
                gate.before_ingest(timeline.cursor(), stop, draining)?;
            }
        }
        // Issue #3214: time the bus did not run is not its sources' silence.
        let now = Instant::now();
        if cut_sleep(now, &epoch) {
            restart_after_sleep(&mut clock, &mut system);
            slept = true;
        }
        let unwatched = watch.look(now);
        activity.excuse_unwatched(unwatched, now);
        if !slept && !unwatched.is_zero() {
            stall.note_pause(BusPause::noticed(
                unwatched,
                now,
                BusWritten::so_far(&timeline, system.as_ref(), retired_system),
                receiver.is_some().then_some(activity.placed),
                system.as_ref().map(|slot| slot.last_placed),
            ));
        }
        let placement = Placement {
            epoch: epoch.get(),
            playout_delay,
            output_behind: stall.output_behind(Instant::now()),
            backlog_frames: stall.backlog_frames(),
            late_start: stall.late_start,
        };
        let mut loss_reason = None;
        if let Some(receiver) = receiver.as_ref() {
            let disconnected = ingest_pending(
                &mut early,
                receiver,
                &mut timeline,
                &mut clock,
                generation,
                placement,
                settings,
                || microphone_room().delay_frames_for(hand_over_age(&producer_stats)),
                &stats,
                &totals,
                &mut activity,
            );
            let microphone_delay =
                microphone_room().delay_frames_for(hand_over_age(&producer_stats));
            if microphone_delay > logged_delay {
                tracing::info!(
                    later_ms = (microphone_delay - timing.microphone_delay_frames) as f64 / 48.0,
                    "Microphone buffers older than the mix waits are placed this much later."
                );
            }
            logged_delay = microphone_delay;
            loss_reason = microphone_loss_reason(
                disconnected,
                activity.arrival.elapsed(),
                activity.live.elapsed(),
                source_stall_timeout,
            );
        }
        match loss_reason {
            // After the main recording's end no loss is news. Without its
            // receiver a stopped microphone is not handed to the next recording.
            Some(reason) if separate_rest.is_some() => {
                if matches!(reason, SourceLossReason::CaptureStopped) {
                    *receiver = None;
                }
            }
            Some(SourceLossReason::CaptureStopped) => {
                *receiver = None;
                microphone_fault = TimelineFault::default();
                let detail = producer.as_ref().and_then(ManagedProducer::stop_reason);
                {
                    let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                    shared.owner_present = false;
                    if let Some(old) = producer.take() {
                        retire_microphone(old, &mut shared.retiring, retired);
                    }
                    stats.mark_source_lost_at(Instant::now());
                }
                producer_stats = None;
                push_microphone_loss(
                    shared,
                    &stats,
                    SourceLossReason::CaptureStopped,
                    generation,
                    detail,
                );
            }
            // Plan 076: buffers keep arriving but none place. The input is
            // healthy, so it stays open: reported once, re-anchored, and
            // reported again when it places.
            Some(SourceLossReason::TimelineRejected) => {
                let now = Instant::now();
                if microphone_fault.begin(now, activity.placed) {
                    stats.mark_source_lost_at(now);
                    tracing::warn!(
                        "Microphone buffers keep arriving but none could be placed for {}s; the input stays open.",
                        source_stall_timeout.as_secs_f32()
                    );
                    push_microphone_loss(
                        shared,
                        &stats,
                        SourceLossReason::TimelineRejected,
                        generation,
                        None,
                    );
                }
                if microphone_fault.reanchor_after_output_catches_up(now, &stall) {
                    // The next buffer maps from its capture time, as it did
                    // at session start.
                    clock = None;
                    tracing::warn!("Microphone timeline re-anchored.");
                }
            }
            None => {}
        }
        if separate_rest.is_none()
            && let Some(gap) = microphone_fault.recovered(activity.placed)
        {
            stats.mark_recovered();
            let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
            let recovery = SourceRecovery {
                generation,
                device_name: shared.status.device_name.clone(),
                after_ms: (stats.recording_window_elapsed_secs().unwrap_or_default() * 1_000.0)
                    as u64,
                gap_ms: gap.as_millis() as u64,
            };
            tracing::info!(
                gap_ms = recovery.gap_ms,
                "Microphone audio is placed again; its timeline loss ended."
            );
            shared.recoveries.push_back(recovery);
        }
        if let Some(slot) = system.as_mut() {
            slot.account_producer_drops();
            slot.output_behind = placement.output_behind;
            slot.backlog_frames = placement.backlog_frames;
            slot.late_start = placement.late_start;
            // No stall rule here (decision 11): only the platform's failure
            // signal or the end of the stream retires a system source.
            let health = slot.ingest_health(epoch.get());
            if separate_rest.is_none() {
                handle_slot_health(slot, health, timeline.cursor(), shared);
            }
        }
        if echo_slot != system.is_some() {
            echo_slot = system.is_some();
            echo_logged = false;
            echo.system_changed();
        }
        if let Some(found) = echo.take_detection()
            && let Some(slot) = system.as_mut()
            && slot.exit.is_none()
        {
            let cutover_sample = timeline.cursor();
            if echo_guard.load(Ordering::Acquire) {
                tracing::warn!(
                    lag_ms = found.lag_ms,
                    correlation = found.correlation,
                    "System audio carries the stream back into itself; pausing it."
                );
                slot.begin_exit(SlotExit::EchoPaused {
                    cutover_sample,
                    lag_ms: found.lag_ms,
                });
            } else if !echo_logged {
                echo_logged = true;
                tracing::warn!(
                    lag_ms = found.lag_ms,
                    "System audio carries the stream back into itself; the echo guard is off."
                );
            }
        }
        // With the main recording at its end nothing stalls any more, and what
        // is still queued is owed to the separate files.
        if separate_rest.is_none() {
            let now = Instant::now();
            let wall_cursor = wall_cursor_at(now, epoch.get(), playout_delay);
            if let Some(report) = stall.observe(
                now,
                wall_cursor.saturating_sub(timeline.cursor()),
                BusWritten::so_far(&timeline, system.as_ref(), retired_system),
            ) {
                publish_output_stall(shared, report);
            }
            let floor = stall.stale_floor(wall_cursor);
            timeline.discard_before(floor);
            if let Some(slot) = system.as_mut() {
                slot.timeline.discard_before(floor);
            }
        }
        let next = epoch.get()
            + playout_delay
            + Duration::from_nanos(
                (timeline.cursor() + CHUNK_FRAMES as u64) * 1_000_000_000
                    / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
            );
        let next = drain.map_or(next, |drain| next.min(drain.flush_at));
        if let Some(remaining) = next.checked_duration_since(Instant::now()) {
            // Nothing happens between chunks: capture is placed by its own
            // timestamps, and every command takes effect at a chunk's start,
            // read at the top of the pass that writes it. So one wake a chunk
            // is enough; a 2 ms poll cost five (plan 280 A5).
            thread::sleep(remaining.min(CHUNK_DURATION));
            continue;
        }
        diagnostics.max_lateness = diagnostics
            .max_lateness
            .max(Instant::now().saturating_duration_since(next));
        let mut ramp_old = false;
        let mut ramp_in = false;
        if let Some(handoff) = pending.as_mut() {
            match handoff.action(
                timeline.cursor(),
                Instant::now(),
                stop.load(Ordering::Acquire) || draining.load(Ordering::Acquire),
            ) {
                HandoffAction::Continue => {}
                HandoffAction::RampOld => {
                    handoff.old_ramped_down = true;
                    ramp_old = true;
                }
                HandoffAction::Cancel => {
                    let mut handoff = pending.take().expect("pending handoff");
                    ramp_in = handoff.old_ramped_down;
                    // A cancelled candidate closes on its own thread like a
                    // replaced microphone, holding its pool slot until then.
                    // Its receipt goes to `retiring` so the next switch waits
                    // for it instead of failing "still opening or closing".
                    if let Some(owner) = handoff.command.candidate.take() {
                        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                        retire_microphone(owner, &mut shared.retiring, retired);
                    }
                    let _ = handoff.command.acknowledgement.send(Err(anyhow::anyhow!("The prepared microphone became unavailable or the source change was cancelled before cutover.")));
                }
                HandoffAction::Commit => {
                    let mut handoff = pending.take().expect("pending handoff");
                    let mut coordinator = handoff
                        .command
                        .coordinator
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    let validated = coordinator
                        .validate_commit(&handoff.command.request)
                        .and_then(|()| {
                            if matches!(handoff.command.purpose, HandoffPurpose::Restore { .. }) {
                                coordinator.validate_microphone_restoration(
                                    &handoff.command.request,
                                    handoff
                                        .command
                                        .candidate
                                        .as_ref()
                                        .map(|candidate| candidate.device_id.as_str()),
                                )
                            } else {
                                Ok(())
                            }
                        });
                    if let Err(error) = validated {
                        ramp_in = handoff.old_ramped_down;
                        // A superseded candidate closes like a cancelled one.
                        if let Some(owner) = handoff.command.candidate.take() {
                            let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                            retire_microphone(owner, &mut shared.retiring, retired);
                        }
                        let _ = handoff
                            .command
                            .acknowledgement
                            .send(Err(anyhow::anyhow!(error.message())));
                    } else {
                        let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                        if draining.load(Ordering::Acquire) {
                            if let Some(owner) = handoff.command.candidate.take() {
                                retire_microphone(owner, &mut shared.retiring, retired);
                            }
                            let _ = handoff.command.acknowledgement.send(Err(anyhow::anyhow!(
                                "Session audio is draining after Stop."
                            )));
                            continue;
                        }
                        // Selection, route and receipt share this linearization
                        // point with Stop. No write or native close under locks.
                        let previous_identity = (
                            shared.status.device_id.clone(),
                            shared.status.device_name.clone(),
                        );
                        generation = handoff.generation;
                        timeline.select_generation(generation);
                        timeline.counters.discarded_frames += handoff.pcm.counters.discarded_frames;
                        timeline.counters.dropped_frames += handoff.pcm.counters.dropped_frames;
                        timeline.losses.merge(handoff.pcm.losses);
                        timeline.packets = std::mem::take(&mut handoff.pcm.packets);
                        shared.retiring.retain(|(_, completion)| {
                            *completion.borrow() != ProducerCompletion::Closed
                        });
                        if let Some(old) = producer.take() {
                            retire_microphone(old, &mut shared.retiring, retired);
                        }
                        *producer = handoff.command.candidate.take();
                        *receiver = producer
                            .as_mut()
                            .and_then(|producer| producer.receiver.take());
                        producer_stats = producer.as_ref().map(|producer| producer.stats.clone());
                        previous_producer_drops = producer_stats
                            .as_ref()
                            .map_or(0, |stats| stats.dropped_frames());
                        clock = handoff.clock.take();
                        activity = SourceActivity::new(Instant::now());
                        microphone_fault = TimelineFault::default();
                        stats = Arc::new(AudioCaptureStats::default());
                        stats.reset_recording_window();
                        timeline.record_buffered_capture_evidence(&stats, &totals);
                        if producer.is_none() {
                            stats.mark_silent();
                        } else {
                            stats.mark_live();
                        }
                        shared.stats = stats.clone();
                        if let Some(producer) = producer.as_ref() {
                            shared.ever_selected = true;
                            shared.last_selected_name = producer.device_name.clone();
                        }
                        shared.status.generation = generation;
                        shared.owner_present = producer.is_some();
                        shared.status.selected_input = producer.is_some();
                        shared.status.device_id =
                            producer.as_ref().map(|producer| producer.device_id.clone());
                        shared.status.device_name = producer.as_ref().map_or_else(
                            || "No microphone".into(),
                            |producer| producer.device_name.clone(),
                        );
                        #[cfg(debug_assertions)]
                        {
                            shared.caption_injector = producer
                                .as_ref()
                                .and_then(|producer| producer.caption_injector.clone());
                        }
                        let mut receipt = AudioCommitReceipt {
                            session_id: handoff.command.request.session_id.clone(),
                            request_id: handoff.command.request.request_id.clone(),
                            generation,
                            cutover_sample: timeline.cursor(),
                            device_id: shared.status.device_id.clone(),
                            output_observed: false,
                        };
                        match handoff.command.purpose {
                            HandoffPurpose::Release { closed } => {
                                shared.status.device_id = previous_identity.0;
                                shared.status.device_name = previous_identity.1;
                                stats.mark_source_lost_at(Instant::now());
                                let _ = stats.claim_source_loss_event();
                                coordinator.previous_unavailable(&handoff.command.request);
                                receipt.device_id = shared.status.device_id.clone();
                                observe = None;
                                let _ = closed.send(
                                    retired.iter().map(|ticket| ticket.state.clone()).collect(),
                                );
                                let _ = handoff.command.acknowledgement.send(Ok(receipt));
                            }
                            purpose => {
                                shared.status.last_commit = Some(receipt);
                                match purpose {
                                    HandoffPurpose::Commit => {
                                        coordinator
                                            .commit_microphone(&handoff.command.request)
                                            .expect("validated under same mutex");
                                    }
                                    HandoffPurpose::Restore { failure } => {
                                        coordinator
                                            .restore_microphone(
                                                &handoff.command.request,
                                                shared.status.device_id.as_deref(),
                                                failure,
                                            )
                                            .expect("validated restore under same mutex");
                                    }
                                    HandoffPurpose::Release { .. } => unreachable!(),
                                }
                                observe = Some(OutputObservation {
                                    request: handoff.command.request.clone(),
                                    coordinator: handoff.command.coordinator.clone(),
                                    acknowledgement: Some(handoff.command.acknowledgement),
                                });
                            }
                        }
                        ramp_in = true;
                    }
                }
            }
        }
        #[cfg(test)]
        if (ramp_old || ramp_in)
            && let Some((expected_generation, prepare_input)) = shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .cancellation_input
        {
            assert_eq!(
                timeline.generation, expected_generation,
                "cancellation must retain old timeline"
            );
            assert_eq!(
                producer.as_ref().map(|owner| owner.device_id.as_str()),
                Some("microphone:coreaudio:7"),
                "cancellation must retain old physical owner"
            );
            prepare_input(&mut timeline);
        }
        let start = timeline.cursor();
        #[cfg(test)]
        let mix_before = MixCounterSnapshot::capture(&timeline, system.as_ref(), diagnostics);
        let microphone_controls = settings.load();
        let prepared = microphone_denoise.prepare_or_silence(
            &timeline,
            microphone_controls,
            drain.as_ref().map(|drain| drain.target),
            producer.is_some(),
        );
        let mut raw = timeline.render_with_provenance();
        // A frame noise reduction refused silences the microphone for this
        // chunk and the stage re-syncs; nothing else on the bus notices.
        // Reported once per episode, through the sampler like the silence
        // watchdog's events (and claimed by the finalizer after the join).
        if let Some(reason) = prepared.report.filter(|_| separate_rest.is_none()) {
            let after_ms =
                (stats.recording_window_elapsed_secs().unwrap_or_default() * 1_000.0) as u64;
            let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
            let event = MicrophoneDenoiseSilencedEvent {
                generation,
                device_name: shared.status.device_name.clone(),
                after_ms,
                reason,
            };
            tracing::warn!(
                after_ms = after_ms,
                "Noise reduction silenced microphone \"{}\": {reason}.",
                event.device_name
            );
            shared.denoise_events.push_back(event);
        }
        let mut wet = prepared.wet;
        let wet_captured = prepared.captured;
        if ramp_old {
            ramp_through_zero(&mut wet, false);
            ramp_through_zero(&mut raw.samples, false);
        }
        if ramp_in {
            ramp_through_zero(&mut wet, true);
            ramp_through_zero(&mut raw.samples, true);
        }
        let mut system_raw = system.as_mut().map(|slot| {
            debug_assert_eq!(slot.timeline.cursor(), start, "sources render in lockstep");
            slot.render()
        });
        // Plan 189: the soundboard's voices at the board level, re-read per
        // chunk. `None` while nothing plays.
        let mut sounds_raw = sound_voices.render(
            start,
            CHUNK_FRAMES,
            crate::audio::db_to_gain(f32::from_bits(sound_volume_db.load(Ordering::Acquire))),
        );
        if drain.is_some()
            && shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .source_taps
                .is_some()
        {
            let source_end = StopDrain::at(stop_requested_at, epoch.get(), playout_delay).target;
            silence_after_source_boundary(
                &mut raw.samples,
                start,
                source_end.saturating_add(timing.microphone_delay_frames),
            );
            silence_after_source_boundary(
                &mut wet,
                start,
                source_end.saturating_add(timing.microphone_delay_frames),
            );
            if let Some(system_raw) = system_raw.as_mut() {
                silence_after_source_boundary(
                    &mut system_raw.samples,
                    start,
                    source_end.saturating_add(timing.system_delay_frames),
                );
            }
            // Sounds have no bus delay: silent from the stop instant.
            if let Some(sounds_raw) = sounds_raw.as_mut() {
                silence_after_source_boundary(sounds_raw, start, source_end);
            }
        }
        // A ramp-in starts a new or restored input: its fold decides from its
        // own first chunk, not the previous device's channel levels.
        if ramp_in {
            voice_fold = VoiceFold::default();
        }
        let microphone_fold = voice_fold.plan(&raw.samples, 2);
        // Issue 1064: the captured chunk, before the gain and mute the user
        // controls, feeds the silence watchdog. A ramp chunk, a draining bus,
        // a muted or absent microphone and an input that is not live are
        // ineligible: the mute is the user's, the loss and reopen flows own
        // the rest.
        {
            let (peak, captured_frames) = captured_peak(&raw);
            let active_generation =
                (producer.is_some() && !draining.load(Ordering::Acquire)).then_some(generation);
            let captured = epoch.get()
                + Duration::from_nanos(
                    start.saturating_sub(logged_delay) * 1_000_000_000
                        / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
                );
            let eligible = active_generation.is_some()
                && separate_rest.is_none()
                && !ramp_in
                && !ramp_old
                && !settings.load().muted
                && !settings.muted_within(captured, captured + CHUNK_DURATION)
                && start >= timeline.silenced_to
                && stats.input_state() == NativeAudioInputState::Live;
            sync_microphone_reference(
                &mut microphone_reference,
                active_generation,
                eligible,
                || {
                    let device_name = shared
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .status
                        .device_name
                        .clone();
                    MicrophoneReference::start(&device_name)
                },
            );
            let reference = |run_start_frame| {
                let Some(reference) = microphone_reference
                    .as_ref()
                    .and_then(|(_, reference)| reference.as_ref())
                else {
                    return ReferenceHearing::Unknown;
                };
                microphone_reference_window(
                    epoch.get(),
                    run_start_frame,
                    start,
                    timing.microphone_delay_frames,
                )
                .map_or(ReferenceHearing::Unknown, |window| {
                    reference.hearing(Instant::now(), window)
                })
            };
            silence_watchdog.select_microphone(active_generation);
            if let Some(verdict) =
                silence_watchdog.observe(peak, captured_frames, eligible, start, reference)
            {
                let after_ms =
                    (stats.recording_window_elapsed_secs().unwrap_or_default() * 1_000.0) as u64;
                let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
                shared.microphone_silent = silence_watchdog.is_silent();
                let event = MicrophoneSilenceEvent {
                    change: verdict.change(),
                    generation,
                    device_name: shared.status.device_name.clone(),
                    after_ms,
                    silent_ms: verdict.silent_ms(),
                };
                match event.change {
                    MicrophoneSilenceChange::Silent => tracing::warn!(
                        after_ms = after_ms,
                        "Microphone \"{}\" captured only digital silence for {} ms.",
                        event.device_name,
                        event.silent_ms
                    ),
                    MicrophoneSilenceChange::Recovered => tracing::info!(
                        after_ms = after_ms,
                        "Microphone \"{}\" has sound again after {} ms of silence.",
                        event.device_name,
                        event.silent_ms
                    ),
                }
                shared.silence_events.push_back(event);
            }
        }
        let prepared_samples = microphone_denoise
            .select(
                &raw,
                &wet,
                &wet_captured,
                microphone_controls,
                microphone_fold,
            )
            .map(|selected| {
                timeline.account_prepared_chunk(&mut raw, &selected.captured);
                selected.samples
            });
        let system_samples = match system_raw.as_ref() {
            Some(system_raw) => Some(system_raw.samples.as_slice()),
            None if sounds_raw.is_some() => {
                silence.clear();
                silence.resize(raw.samples.len(), 0.0);
                Some(silence.as_slice())
            }
            None => None,
        };
        let chunk = BusChunk {
            microphone: prepared_samples.as_deref().unwrap_or(&raw.samples),
            settings,
            prepared: prepared_samples.is_some(),
            fold: microphone_fold,
            system: system_samples,
            system_settings,
            sounds: sounds_raw.as_deref(),
            limiter,
            kept_for: stall.chunk_kept_for(
                start,
                wall_cursor_at(Instant::now(), epoch.get(), playout_delay),
            ),
        };
        if let Some(rest) = separate_rest.as_ref() {
            chunk.write_for_separate_files(&mut separate_writer, draining)?;
            rest.taps.offer_rest(
                &separate_writer.microphone,
                system_samples.map(|_| separate_writer.system.as_slice()),
            );
            if system.as_ref().is_some_and(|slot| slot.ramp.closed()) {
                let slot = system.take().expect("closed system slot");
                system_lost.merge(slot.timeline.lost_ahead);
                retire_system_slot(slot, shared, &system_stats, system_retired, &diagnostics);
            }
            continue;
        }
        let write_started = Instant::now();
        let mut deferred_health = Vec::new();
        let mut wait = || {
            let now = Instant::now();
            let slept = cut_sleep(now, &epoch);
            if slept {
                restart_after_sleep(&mut clock, &mut system);
            }
            // A stop that arrives mid-write drains too, until its deadline.
            if stop.load(Ordering::Acquire) && {
                let at_stop = *cursor_at_stop.get().get_or_insert(timeline.cursor());
                cursor_at_stop.set(Some(at_stop));
                note_stop(&mut timeline, system.as_mut());
                stop_drain(at_stop).done(0, Instant::now())
            } {
                write_stop.store(true, Ordering::Release);
            }
            if draining.load(Ordering::Acquire) {
                retire_draining_sources(
                    producer,
                    receiver,
                    &mut pending,
                    &commands,
                    shared,
                    retired,
                );
                *receiver = None;
                producer_stats = None;
            }
            // The FIFO reader is behind. Keep ingesting so a bursty reader
            // never pushes the microphone into the timeline's drop path, and
            // keep the stall episode current (plan 076): a reader that stops
            // for seconds is the output's fault, not the sources'.
            let unwatched = watch.look(now);
            activity.excuse_unwatched(unwatched, now);
            if !slept && !unwatched.is_zero() {
                stall.note_pause(BusPause::noticed(
                    unwatched,
                    now,
                    BusWritten::so_far(&timeline, system.as_ref(), retired_system),
                    receiver.is_some().then_some(activity.placed),
                    system.as_ref().map(|slot| slot.last_placed),
                ));
            }
            if let Some(report) = stall.observe(
                now,
                wall_cursor_at(now, epoch.get(), playout_delay).saturating_sub(timeline.cursor()),
                BusWritten::so_far(&timeline, system.as_ref(), retired_system),
            ) {
                publish_output_stall(shared, report);
            }
            let placement = Placement {
                epoch: epoch.get(),
                playout_delay,
                output_behind: stall.output_behind(now),
                backlog_frames: stall.backlog_frames(),
                late_start: stall.late_start,
            };
            if let Some(receiver) = receiver.as_ref() {
                ingest_pending(
                    &mut early,
                    receiver,
                    &mut timeline,
                    &mut clock,
                    generation,
                    placement,
                    settings,
                    || microphone_room().delay_frames_for(hand_over_age(&producer_stats)),
                    &stats,
                    &totals,
                    &mut activity,
                );
            }
            if let Some(slot) = system.as_mut() {
                // A stop is sticky (failure slot or EOF): the next pacing
                // pass observes it again and ramps the slot out. The edges
                // of a timeline loss are kept for that pass.
                slot.output_behind = placement.output_behind;
                slot.backlog_frames = placement.backlog_frames;
                slot.late_start = placement.late_start;
                match slot.ingest_health(epoch.get()) {
                    SlotHealth::Healthy | SlotHealth::Stopped(_) => {}
                    health => deferred_health.push(health),
                }
            }
            thread::sleep(Duration::from_millis(1));
        };
        let outcome = chunk.write(&mut writer, &mut output, &write_stop, draining, &mut wait);
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                log_bus_summary(&timeline, &diagnostics, &format!("ended ({error})"));
                // Whatever ended it: after Stop the separate files still get
                // theirs. This chunk first, whole; the main file may have half.
                if !stop.load(Ordering::Acquire) {
                    return Err(error);
                }
                let rest = match SeparateRest::begin(shared, Err(error), start) {
                    Ok(rest) => rest,
                    Err(main_end) => return main_end,
                };
                output = BusOutput::SeparateFilesOnly;
                chunk.write_for_separate_files(&mut separate_writer, draining)?;
                rest.taps.offer_rest(
                    &separate_writer.microphone,
                    system_samples.map(|_| separate_writer.system.as_slice()),
                );
                separate_rest = Some(rest);
                observe = None;
                (stats, totals) = Default::default();
                continue;
            }
        };
        // Stop's last chunks can find the pipe full, and the main file gets
        // silence for the late part. The separate files wait for nobody then, so
        // they get the sound.
        let whole_for_separate = outcome.stale_from().is_some()
            && stop.load(Ordering::Acquire)
            && shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .source_taps
                .is_some();
        if whole_for_separate {
            chunk.write_for_separate_files(&mut separate_writer, draining)?;
        }
        // The microphone tap (captions, Buddy voice activity, the mic meter)
        // is the processed microphone chunk as written, before any sum
        // (decision 5). On both paths it is the clamped ingredient, not the
        // limited output (plan 200 A2): without a system slot it equals the
        // written chunk while the microphone stays under the ceiling.
        // Plan 092 Phase C: the written chunk is what the recording and the
        // stream get, so it feeds the master meter.
        // PERF-04: the samples are in `writer`; the microphone moves into the
        // caption frame below and goes back after the caption tap.
        let mut clipped_samples = 0;
        let master_levels = ChunkLevels::of(&writer.written);
        let microphone_samples = std::mem::take(&mut writer.microphone);
        let (stale_from, mixed, sounds_levels) = match outcome {
            ChunkOutcome::Microphone(write) => {
                limiter = write.limiter;
                clipped_samples = write.clipped_samples;
                (write.written.stale_from, None, None)
            }
            ChunkOutcome::Mixed(mixed) => {
                limiter = mixed.limiter;
                // Plan 189: the sounds meter reads the sounds as written;
                // the taps, captions and the mic meter below never see them.
                let sounds_levels = mixed.sounds.then(|| ChunkLevels::of(&writer.sounds));
                (
                    mixed.written.stale_from,
                    Some((writer.system.as_slice(), mixed.clipped_samples)),
                    sounds_levels,
                )
            }
        };
        // Plan 157: the ISO files get the SAME written ingredients the Combined
        // sum was built from — a stale or draining suffix is zeros in both,
        // except a stale one after Stop.
        if let Some(taps) = shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .source_taps
            .clone()
        {
            if whole_for_separate {
                taps.offer_chunk(
                    &separate_writer.microphone,
                    mixed.map(|_| separate_writer.system.as_slice()),
                );
            } else {
                taps.offer_chunk(
                    &microphone_samples,
                    mixed.map(|(system_samples, _)| system_samples),
                );
            }
        }
        let microphone_levels = ChunkLevels::of(&microphone_samples);
        let system_levels = mixed
            .as_ref()
            .map(|(system_samples, _)| ChunkLevels::of(system_samples));
        diagnostics.max_write_stall = diagnostics.max_write_stall.max(write_started.elapsed());
        stall.note_write_wait(write_started.elapsed());
        if let Some(slot) = system.as_mut() {
            let cursor = timeline.cursor();
            for health in deferred_health {
                handle_slot_health(slot, health, cursor, shared);
            }
        }
        timeline.account_stale_chunk(&raw, stale_from);
        if let Some(from) = stale_from {
            timeline.losses.stale_written += (CHUNK_FRAMES - from) as u64;
            // The written suffix was intentionally silenced. Do not let its
            // recurrent/filter history reappear in later recovered output.
            microphone_denoise.generation = None;
        }
        #[cfg(test)]
        if ramp_old {
            let observer = shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .after_ramp
                .clone();
            if let Some(observer) = observer {
                observer(start);
            }
        }
        if !draining.load(Ordering::Acquire) {
            let mixing_system = system.as_ref().is_some_and(|slot| slot.exit.is_none());
            echo.chunk(
                &microphone_samples,
                mixed.filter(|_| mixing_system).map(|(system, _)| system),
            );
        }
        let frame = AudioFrame {
            timestamp_micros: start * 1_000_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
            captured_within: None,
            captured_at: epoch.get()
                + Duration::from_nanos(start * 1_000_000_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE)),
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples: microphone_samples,
        };
        stats.record_live_peak(
            frame
                .samples
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
        );
        totals.record_live_peak(
            frame
                .samples
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
        );
        // A draining bus writes silence after capture ended: no caption tap.
        if !draining.load(Ordering::Acquire) {
            // The caption tap is process-global and unit tests run in
            // parallel: a test bus feeding it put a frame into a caption
            // fixture's tap ("[10, 11]" on a Windows runner). Test buses
            // report their frames through `caption_observer` instead.
            #[cfg(not(test))]
            crate::captions::offer_caption_frame(&frame);
            // Plan 260 S1.8c c4a: the backend's room microphone while this
            // session owns the device (off unless the room asks).
            #[cfg(not(test))]
            crate::room_microphone::session_tap::offer(&frame);
            #[cfg(test)]
            {
                let observer = shared
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .caption_observer
                    .clone();
                if let Some(observer) = observer {
                    observer(&frame);
                }
            }
        }
        writer.microphone = frame.samples;
        if let (Some((system_samples, _)), Some(slot), Some(system_raw)) =
            (mixed.as_ref(), system.as_mut(), system_raw.as_ref())
        {
            slot.timeline.account_stale_chunk(system_raw, stale_from);
            if let Some(from) = stale_from {
                slot.timeline.losses.stale_written += (CHUNK_FRAMES - from) as u64;
            }
            system_stats.record_live_peak(
                system_samples
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
            );
            let after = slot.timeline.counters();
            system_stats
                .record_captured_frames(after.captured_frames - slot.accounted.captured_frames);
            system_stats
                .record_generated_frames(after.generated_frames - slot.accounted.generated_frames);
            system_stats
                .record_dropped_frames(after.dropped_frames - slot.accounted.dropped_frames);
            slot.accounted = after;
        }
        let after = timeline.counters();
        stats.record_captured_frames(after.captured_frames - accounted.captured_frames);
        stats.record_generated_frames(after.generated_frames - accounted.generated_frames);
        stats.record_dropped_frames(after.dropped_frames - accounted.dropped_frames);
        totals.record_captured_frames(after.captured_frames - accounted.captured_frames);
        totals.record_generated_frames(after.generated_frames - accounted.generated_frames);
        totals.record_dropped_frames(after.dropped_frames - accounted.dropped_frames);
        accounted = after;
        let sound_missing = stall.sound_missing(BusWritten::so_far(
            &timeline,
            system.as_ref(),
            retired_system,
        ));
        {
            let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
            shared.missing_sound.note(sound_missing, || {
                // A loss lies between what this chunk captured and now.
                let now = Instant::now();
                let captured = epoch.get()
                    + Duration::from_nanos(
                        start.saturating_sub(logged_delay) * 1_000_000_000
                            / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
                    );
                let muted = |settings: &AudioProcessingSettingsHandle| {
                    settings.load().muted || settings.muted_within(captured, now)
                };
                (muted(settings), muted(system_settings))
            });
            shared.status.sample_cursor = timeline.cursor();
            shared.status.counters = after;
            // Plan 200 A2: clipping counts on every path.
            let clipped = mixed
                .as_ref()
                .map_or(clipped_samples, |(_, clipped)| *clipped);
            shared.mix_clipped_samples += clipped;
            shared.levels.master_clipped_samples += clipped;
            shared.levels.microphone.add(microphone_levels);
            if let Some(system_levels) = system_levels {
                shared.levels.system.add(system_levels);
            }
            if let Some(sounds_levels) = sounds_levels {
                shared.levels.sounds.add(sounds_levels);
            }
            shared.levels.master.add(master_levels);
            #[cfg(test)]
            if let Some(observation) = &shared.mix_observation {
                observation.lock().unwrap().completed(
                    mix_before,
                    MixCounterSnapshot::capture(&timeline, system.as_ref(), diagnostics),
                    stale_from,
                    Instant::now(),
                );
            }
        }
        if draining.load(Ordering::Acquire) {
            cancel_drain_observation(&mut observe);
        }
        if let Some(OutputObservation {
            request,
            coordinator,
            acknowledgement,
        }) = observe.as_mut()
        {
            let mut coordinator = coordinator.lock().unwrap_or_else(|p| p.into_inner());
            let mut shared = shared.lock().unwrap_or_else(|p| p.into_inner());
            if draining.load(Ordering::Acquire) {
                if let Some(acknowledgement) = acknowledgement.take() {
                    let _ = acknowledgement.send(Err(anyhow::anyhow!(
                        "Session audio is draining after Stop."
                    )));
                }
                continue;
            }
            if let Some(receipt) = shared.status.last_commit.as_mut() {
                receipt.output_observed |= stale_from.is_none()
                    && (request.device_id.is_none()
                        || raw.captured.iter().all(|captured| *captured));
                if receipt.output_observed {
                    coordinator.observe_output(&request.session_id, &request.request_id);
                }
                if let Some(acknowledgement) = acknowledgement.take() {
                    let _ = acknowledgement.send(Ok(receipt.clone()));
                }
            }
        }
        if system.as_ref().is_some_and(|slot| slot.ramp.closed()) {
            let slot = system.take().expect("closed system slot");
            retired_system = retired_system.with(&slot.timeline);
            system_lost.merge(slot.timeline.lost_ahead);
            retire_system_slot(slot, shared, &system_stats, system_retired, &diagnostics);
        }
        retired.retain(CompletionTicket::running);
        system_retired.retain(CompletionTicket::running);
    }
    if let Some(slot) = system.as_ref() {
        system_lost.merge(slot.timeline.lost_ahead);
    }
    note_lost_at_stop(shared, timeline.lost_ahead, system_lost);
    if let Some(rest) = separate_rest {
        rest.log(
            timeline.cursor(),
            drain.map_or(timeline.cursor(), |drain| drain.target),
        );
        rest.main_end?;
        if let Some(slot) = system.take() {
            retire_system_slot(slot, shared, &system_stats, system_retired, &diagnostics);
        }
        return Ok(());
    }
    if let Some(report) = stall.finish(
        Instant::now(),
        BusWritten::so_far(&timeline, system.as_ref(), retired_system),
    ) {
        publish_output_stall(shared, report);
    }
    if let Some(slot) = system.take() {
        retire_system_slot(slot, shared, &system_stats, system_retired, &diagnostics);
    }
    log_bus_summary(&timeline, &diagnostics, "stopped");

    Ok(())
}

/// Tells the separate files what each source lost of the sound owed at Stop.
fn note_lost_at_stop(
    shared: &std::sync::Mutex<AudioShared>,
    microphone: LostSound,
    system: LostSound,
) {
    let taps = shared
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .source_taps
        .clone();
    let Some(taps) = taps else {
        return;
    };
    if microphone.frames() + system.frames() > 0 {
        let ms = |lost: LostSound| lost.frames() * 1_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE);
        tracing::warn!(
            microphone_ms = ms(microphone),
            system_ms = ms(system),
            "The mix ran too far behind at Stop; the separate files are silent where it lost sound."
        );
    }
    taps.note_lost(microphone, system);
}

/// What the denoise stage hands the bus for one output chunk.
struct PreparedDenoise {
    /// The wet (denoised, gained) stereo chunk; exact zeros where the stage
    /// silenced it.
    wet: Vec<f32>,
    /// Per frame: the wet sample comes from captured input.
    captured: Vec<bool>,
    /// A silenced episode began on this chunk: the processor's refusal, to
    /// report once.
    report: Option<&'static str>,
}

impl PreparedDenoise {
    fn silent(report: Option<&'static str>) -> Self {
        Self {
            wet: vec![0.0; CHUNK_FRAMES * 2],
            captured: vec![false; CHUNK_FRAMES],
            report,
        }
    }
}

/// Stateful work occurs once per source interval, before any output retry.
/// Only two future input provenance blocks are retained. Late PCM cannot
/// replace an input that has already advanced recurrent state.
struct MicrophoneDenoiseTimeline {
    processor: Option<crate::microphone_denoise::RnnoiseProcessor>,
    generation: Option<u64>,
    expected_output: u64,
    discarded_behind_cap: u64,
    next_input: u64,
    provenance: VecDeque<Vec<bool>>,
    fold: VoiceFold,
    wet_mix: f32,
    /// A refusal was reported and the stage has not yet processed
    /// [`MICROPHONE_DENOISE_EPISODE_RECOVERY`] of clean input since.
    silenced_episode: bool,
    /// Frames processed cleanly since the last refusal.
    clean_frames: u64,
}

impl MicrophoneDenoiseTimeline {
    fn new() -> Self {
        Self {
            processor: None,
            generation: None,
            expected_output: 0,
            discarded_behind_cap: 0,
            next_input: 0,
            provenance: VecDeque::new(),
            fold: VoiceFold::default(),
            wet_mix: 0.0,
            silenced_episode: false,
            clean_frames: 0,
        }
    }

    /// Never fails: a refused or failed frame silences the chunk while On and
    /// the stage re-syncs from the next one, the way a generation change or
    /// a discard already does. The bus, system audio and sounds never notice.
    fn prepare_or_silence(
        &mut self,
        timeline: &AudioTimeline,
        settings: AudioProcessingSettings,
        horizon: Option<u64>,
        producer_present: bool,
    ) -> PreparedDenoise {
        let enabled =
            settings.noise_suppression == crate::protocol::MicrophoneNoiseSuppression::Rnnoise;
        // A session that stays Off never constructs the model or runs it.
        // The first On constructs it from the model `microphone_denoise::prewarm`
        // parsed off this thread; once enabled, the stage retains adaptive
        // history through subsequent bypasses.
        let activated = self.processor.is_some() || enabled;
        if !(activated && (producer_present || !timeline.packets.is_empty())) {
            // Preserve any captured stop/EOF tail, but never run a model on a
            // no-input/system-only bus, even when RNNoise remains selected.
            self.generation = None;
            return PreparedDenoise::silent(None);
        }
        match self.prepare(timeline, settings, horizon) {
            Ok((wet, captured)) => {
                let recovery = (MICROPHONE_DENOISE_EPISODE_RECOVERY.as_secs_f64()
                    * f64::from(NATIVE_AUDIO_SAMPLE_RATE))
                .round() as u64;
                self.clean_frames = self.clean_frames.saturating_add(CHUNK_FRAMES as u64);
                if self.clean_frames >= recovery {
                    self.silenced_episode = false;
                }
                PreparedDenoise {
                    wet,
                    captured,
                    report: None,
                }
            }
            Err(reason) => {
                // While On the chunk is exact zeros, never untreated audio:
                // the model forgets the bad input and the next chunk re-syncs
                // as after a discard. Off keeps its dry output; the reset is
                // the whole consequence, and no episode is reported.
                if let Some(processor) = self.processor.as_mut() {
                    processor.reset();
                }
                self.generation = None;
                self.clean_frames = 0;
                let report = (enabled && !self.silenced_episode).then_some(reason);
                if report.is_some() {
                    self.silenced_episode = true;
                }
                PreparedDenoise::silent(report)
            }
        }
    }

    fn prepare(
        &mut self,
        timeline: &AudioTimeline,
        settings: AudioProcessingSettings,
        horizon: Option<u64>,
    ) -> Result<(Vec<f32>, Vec<bool>), &'static str> {
        let start = timeline.cursor();
        // Discarding queued audio leaves cursor/generation unchanged, but
        // invalidates both consumed lookahead and recurrent/filter history.
        if self.generation != Some(timeline.generation)
            || self.expected_output != start
            || self.discarded_behind_cap != timeline.losses.discarded_behind_cap
        {
            if let Some(processor) = self.processor.as_mut() {
                processor.reset();
            }
            self.generation = Some(timeline.generation);
            self.discarded_behind_cap = timeline.losses.discarded_behind_cap;
            self.next_input = start;
            self.provenance.clear();
            self.fold = VoiceFold::default();
        }
        let processor = self
            .processor
            .get_or_insert_with(crate::microphone_denoise::RnnoiseProcessor::new);
        let mut wet = [0.0; CHUNK_FRAMES];
        while self.next_input <= start + crate::microphone_denoise::DELAY_SAMPLES as u64 {
            let input = timeline.peek_source(self.next_input, horizon);
            let gain = crate::audio::db_to_gain(settings.gain_db);
            let fold = self.fold.plan(&input.samples, 2);
            let mono = std::array::from_fn(|i| {
                fold.fold(
                    input.samples[i * 2],
                    input.samples[i * 2 + 1],
                    i,
                    CHUNK_FRAMES,
                ) * gain
            });
            wet = processor.process_frame(&mono)?;
            self.provenance.push_back(input.captured);
            self.next_input += CHUNK_FRAMES as u64;
        }
        self.expected_output = start + CHUNK_FRAMES as u64;
        let captured = self
            .provenance
            .pop_front()
            .expect("one prepared source interval");
        Ok((
            wet.iter().flat_map(|sample| [*sample, *sample]).collect(),
            captured,
        ))
    }

    /// Gain is already captured in the wet frame; safety mute is applied later
    /// by the writer using the latest control value. Off steady-state bypasses
    /// this method's output and retains the legacy writer byte for byte.
    fn select(
        &mut self,
        raw: &RenderedPcm,
        wet: &[f32],
        wet_captured: &[bool],
        settings: AudioProcessingSettings,
        fold: FoldPlan,
    ) -> Option<RenderedPcm> {
        let enabled =
            settings.noise_suppression == crate::protocol::MicrophoneNoiseSuppression::Rnnoise;
        if !enabled && self.wet_mix == 0.0 {
            return None;
        }
        let dry_gain = crate::audio::db_to_gain(settings.gain_db);
        let direction = if enabled { 1.0 } else { -1.0 };
        let mut output = Vec::with_capacity(raw.samples.len());
        let mut captured = Vec::with_capacity(raw.captured.len());
        for (index, (dry, wet)) in raw
            .samples
            .chunks_exact(2)
            .zip(wet.chunks_exact(2))
            .enumerate()
        {
            self.wet_mix = (self.wet_mix + direction / RAMP_FRAMES as f32).clamp(0.0, 1.0);
            // At full wet the dry term is zero by construction, not by
            // multiplication: a non-finite raw sample times zero is NaN, and
            // nothing non-finite may reach a writer, tap, meter or limiter.
            // Mid-ramp a non-finite dry sample counts as silence for the
            // same reason.
            let dry = if self.wet_mix < 1.0 {
                let dry = fold.fold(dry[0], dry[1], index, CHUNK_FRAMES)
                    * dry_gain
                    * (1.0 - self.wet_mix);
                if dry.is_finite() { dry } else { 0.0 }
            } else {
                0.0
            };
            let sample = dry + wet[0] * self.wet_mix;
            output.extend([sample, sample]);
            // A blend is captured when either nonzero contribution comes
            // from capture. The dry-only suffix of a bypass ramp stays real
            // PCM even if that interval arrived too late for wet lookahead.
            captured.push(
                (self.wet_mix < 1.0 && raw.captured[index])
                    || (self.wet_mix > 0.0 && wet_captured[index]),
            );
        }
        Some(RenderedPcm {
            samples: output,
            captured,
        })
    }
}

enum ChunkOutcome {
    Microphone(MicrophoneWrite),
    Mixed(MixedWrite),
}

/// The writer's buffers (PERF-04). The bus owns one for its lifetime and every
/// chunk reuses it: the samples are in here, the write outcomes carry only the
/// scalars. Each chunk resets the "as written" buffers to zeros (as fresh
/// buffers were) and each attempt replaces the per-attempt buffers whole, so
/// nothing carries over from an earlier chunk. A warmed scratch writes a chunk,
/// retries included, without allocating.
#[derive(Default)]
struct WriterScratch {
    /// The chunk's PCM as bytes; the write position moves through it.
    bytes: Vec<u8>,
    /// One microphone-only attempt: the folded, limited samples.
    rendered: Vec<f32>,
    /// One microphone-only attempt: the limiter's per-sample flags.
    flags: Vec<bool>,
    /// One mixed attempt.
    mix: MixScratch,
    /// The chunk exactly as written, decoded from `bytes` (the master meter).
    written: Vec<f32>,
    /// The processed microphone ingredient (fold, gain, mute, clamped at full
    /// scale; zero where the chunk went stale or drained), the same on both
    /// paths. The taps, the microphone meter, the echo reference and the
    /// caption frame read this, so the Microphone file and meter get the same
    /// signal whether or not anything is mixed (plan 200 A2).
    microphone: Vec<f32>,
    /// Mixed path: the gained system contribution as written.
    system: Vec<f32>,
    /// Mixed path, plan 189: the soundboard's contribution as written.
    sounds: Vec<f32>,
    /// Per sample as written: the limiter pulled it under its ceiling.
    clipped: Vec<bool>,
}

impl WriterScratch {
    /// Starts a chunk of `samples` values: the "as written" buffers become
    /// zeros, like the fresh buffers each chunk used to allocate. Only the
    /// mixed path writes (and resets) `system`.
    fn begin_chunk(&mut self, samples: usize) {
        self.microphone.clear();
        self.microphone.resize(samples, 0.0);
        self.clipped.clear();
        self.clipped.resize(samples, false);
        self.sounds.clear();
    }

    fn clipped_samples(&self) -> u64 {
        self.clipped.iter().filter(|clipped| **clipped).count() as u64
    }
}

struct WrittenChunk {
    stale_from: Option<usize>,
    /// The frame from which a silent drain replaced the chunk with zeros.
    /// Intentional stop silence, never stale capture.
    silent_from: Option<usize>,
}

impl ChunkOutcome {
    fn stale_from(&self) -> Option<usize> {
        match self {
            Self::Microphone(write) => write.written.stale_from,
            Self::Mixed(write) => write.written.stale_from,
        }
    }
}

impl WrittenChunk {
    /// The first frame not written as rendered: a stale suffix, or the
    /// silence of a drain that began mid-chunk.
    fn zeros_from(&self) -> Option<usize> {
        match (self.stale_from, self.silent_from) {
            (Some(stale), Some(silent)) => Some(stale.min(silent)),
            (stale, silent) => stale.or(silent),
        }
    }
}

/// What the microphone-only path wrote, with its limiter. The samples are in
/// the [`WriterScratch`]: `written` and `microphone`.
struct MicrophoneWrite {
    written: WrittenChunk,
    /// Samples the limiter had to pull under its ceiling.
    clipped_samples: u64,
    limiter: PeakLimiter,
}

/// A test's view of one microphone-only write: the scratch's samples, owned.
#[cfg(test)]
struct OwnedWrittenChunk {
    samples: Vec<f32>,
    stale_from: Option<usize>,
}

#[cfg(test)]
struct OwnedMicrophoneWrite {
    written: OwnedWrittenChunk,
    microphone: Vec<f32>,
    clipped_samples: u64,
    limiter: PeakLimiter,
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn write_chunk_with_clock(
    file: &mut impl Write,
    raw: &[f32],
    settings: &AudioProcessingSettingsHandle,
    fold: FoldPlan,
    limiter: PeakLimiter,
    stop: &AtomicBool,
    draining: &AtomicBool,
    now: impl FnMut() -> Instant,
    wait: impl FnMut(),
) -> io::Result<OwnedMicrophoneWrite> {
    write_prepared_chunk_with_clock(
        file, raw, settings, false, fold, limiter, stop, draining, now, wait,
    )
}

/// [`write_prepared_chunk_into`] with a fresh scratch, for tests.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn write_prepared_chunk_with_clock(
    file: &mut impl Write,
    raw: &[f32],
    settings: &AudioProcessingSettingsHandle,
    prepared: bool,
    fold: FoldPlan,
    limiter: PeakLimiter,
    stop: &AtomicBool,
    draining: &AtomicBool,
    now: impl FnMut() -> Instant,
    wait: impl FnMut(),
) -> io::Result<OwnedMicrophoneWrite> {
    let mut scratch = WriterScratch::default();
    let write = write_prepared_chunk_into(
        &mut scratch,
        file,
        raw,
        settings,
        prepared,
        fold,
        limiter,
        CHUNK_KEPT_AT_LEAST,
        stop,
        draining,
        now,
        wait,
    )?;
    Ok(OwnedMicrophoneWrite {
        written: OwnedWrittenChunk {
            samples: scratch.written,
            stale_from: write.written.stale_from,
        },
        microphone: scratch.microphone,
        clipped_samples: write.clipped_samples,
        limiter: write.limiter,
    })
}

/// Denoised PCM already carries the gain it was captured with; mute still
/// follows the latest control on every write attempt.
fn writer_controls(
    settings: &AudioProcessingSettingsHandle,
    prepared: bool,
) -> AudioProcessingSettings {
    let mut controls = settings.load();
    if prepared {
        controls.gain_db = 0.0;
    }
    controls
}

/// The microphone-only write path: the pre-mixer writer plus the peak
/// limiter (plan 200 A2). Under the ceiling with an idle limiter the bytes
/// are exactly the pre-mixer writer's. `fold` is planned once per chunk, so a
/// re-render under new controls folds the chunk the same way; like the mixed
/// path, each attempt re-limits from the limiter state at the chunk start.
/// The written chunk and the microphone ingredient are left in `scratch`.
#[allow(clippy::too_many_arguments)]
fn write_prepared_chunk_into(
    scratch: &mut WriterScratch,
    file: &mut impl Write,
    raw: &[f32],
    settings: &AudioProcessingSettingsHandle,
    prepared: bool,
    fold: FoldPlan,
    limiter: PeakLimiter,
    kept_for: Duration,
    stop: &AtomicBool,
    draining: &AtomicBool,
    now: impl FnMut() -> Instant,
    wait: impl FnMut(),
) -> io::Result<MicrophoneWrite> {
    scratch.begin_chunk(raw.len());
    let WriterScratch {
        bytes,
        rendered,
        flags,
        written: decoded,
        microphone,
        clipped,
        ..
    } = scratch;
    let mut limiter_after = limiter;
    let written = write_rendered_chunk(
        file,
        bytes,
        decoded,
        raw.len(),
        |from, bytes| {
            // Unclamped: the limiter, not a clamp at full scale, holds it.
            fold_interleaved_f32_into(
                raw,
                2,
                writer_controls(settings, prepared),
                fold,
                false,
                rendered,
            );
            // The ingredient is clamped, as `mix_chunk_into` clamps it.
            for (ingredient, sample) in microphone[from..].iter_mut().zip(&rendered[from..]) {
                *ingredient = sample.clamp(-1.0, 1.0);
            }
            flags.clear();
            flags.resize(rendered.len(), false);
            let mut chunk_limiter = limiter;
            chunk_limiter.process(rendered, flags);
            clipped[from..].copy_from_slice(&flags[from..]);
            limiter_after = chunk_limiter;
            encode_pcm_from(rendered, from, bytes);
        },
        kept_for,
        stop,
        draining,
        now,
        wait,
    )?;
    if let Some(from) = written.zeros_from() {
        scratch.microphone[from * 2..].fill(0.0);
        scratch.clipped[from * 2..].fill(false);
    }
    Ok(MicrophoneWrite {
        written,
        clipped_samples: scratch.clipped_samples(),
        limiter: limiter_after,
    })
}

/// What the mixed path wrote, with its limiter. The samples are in the
/// [`WriterScratch`]: `written`, `microphone` (zero where the chunk went
/// stale), `system` and, while one plays, `sounds`.
struct MixedWrite {
    written: WrittenChunk,
    /// Plan 189: a sound played, and `WriterScratch::sounds` holds it as
    /// written.
    sounds: bool,
    clipped_samples: u64,
    limiter: PeakLimiter,
}

/// Retry mixing immutable prepared microphone PCM, with latest downstream mute
/// and system controls. DSP state never advances from this callback.
#[allow(clippy::too_many_arguments)]
fn write_prepared_mixed_chunk_into(
    scratch: &mut WriterScratch,
    file: &mut impl Write,
    microphone_raw: &[f32],
    microphone_settings: &AudioProcessingSettingsHandle,
    prepared: bool,
    microphone_fold: FoldPlan,
    system_raw: &[f32],
    system_settings: &AudioProcessingSettingsHandle,
    sounds_raw: Option<&[f32]>,
    limiter: PeakLimiter,
    kept_for: Duration,
    stop: &AtomicBool,
    draining: &AtomicBool,
    now: impl FnMut() -> Instant,
    wait: impl FnMut(),
) -> io::Result<MixedWrite> {
    let length = microphone_raw.len();
    scratch.begin_chunk(length);
    scratch.system.clear();
    scratch.system.resize(length, 0.0);
    let WriterScratch {
        bytes,
        mix,
        written: decoded,
        microphone,
        system,
        clipped,
        ..
    } = scratch;
    let mut limiter_after = limiter;
    let written = write_rendered_chunk(
        file,
        bytes,
        decoded,
        length,
        |from, bytes| {
            limiter_after = mix_chunk_into(
                mix,
                microphone_raw,
                writer_controls(microphone_settings, prepared),
                microphone_fold,
                system_raw,
                system_settings.load(),
                sounds_raw,
                limiter,
            );
            microphone[from..].copy_from_slice(&mix.microphone[from..]);
            system[from..].copy_from_slice(&mix.system[from..]);
            clipped[from..].copy_from_slice(&mix.clipped[from..]);
            encode_pcm_from(&mix.output, from, bytes);
        },
        kept_for,
        stop,
        draining,
        now,
        wait,
    )?;
    if let Some(sounds_raw) = sounds_raw {
        scratch.sounds.extend_from_slice(sounds_raw);
    }
    // What was not written as rendered was written as zeros: a stale suffix,
    // or the silence of a drain that began mid-chunk.
    if let Some(from) = written.zeros_from() {
        scratch.microphone[from * 2..].fill(0.0);
        scratch.system[from * 2..].fill(0.0);
        if sounds_raw.is_some() {
            scratch.sounds[from * 2..].fill(0.0);
        }
        scratch.clipped[from * 2..].fill(false);
    }
    Ok(MixedWrite {
        written,
        sounds: sounds_raw.is_some(),
        clipped_samples: scratch.clipped_samples(),
        limiter: limiter_after,
    })
}

/// Encodes `samples` from sample index `from` into `bytes` (4 little-endian
/// bytes per sample); the bytes before `from` are left as they are.
fn encode_pcm_from(samples: &[f32], from: usize, bytes: &mut [u8]) {
    debug_assert!(samples.len() * 4 <= bytes.len());
    let samples = samples.get(from..).unwrap_or_default();
    for (pcm, sample) in bytes[from * 4..].chunks_exact_mut(4).zip(samples) {
        pcm.copy_from_slice(&sample.to_le_bytes());
    }
}

/// Writes one chunk of `samples` f32 values through `bytes`, then decodes what
/// was written into `decoded`. `render(from, bytes)` encodes the processed
/// chunk from the current controls into `bytes` before each attempt; only the
/// values from sample index `from` (always a whole stereo frame) are used.
/// What is not written after `kept_for` becomes silence.
#[allow(clippy::too_many_arguments)]
fn write_rendered_chunk(
    file: &mut impl Write,
    bytes: &mut Vec<u8>,
    decoded: &mut Vec<f32>,
    samples: usize,
    mut render: impl FnMut(usize, &mut [u8]),
    kept_for: Duration,
    stop: &AtomicBool,
    draining: &AtomicBool,
    mut now: impl FnMut() -> Instant,
    mut wait: impl FnMut(),
) -> io::Result<WrittenChunk> {
    let started = now();
    let mut deadline = started + OUTPUT_WRITE_DEADLINE;
    // Only time this loop ran counts against the output. A computer that
    // slept, or paused the whole backend, comes back with the deadline long
    // past, and FFmpeg slept too: it has not refused anything yet. Each gap
    // still costs [`BUS_UNWATCHED_AFTER`], so a loop that only ever runs late
    // reaches the deadline too.
    let mut watch = BusWatch::new(started);
    bytes.clear();
    bytes.resize(samples * 4, 0);
    let mut written = 0;
    let mut stale_from = None;
    let mut silent_from = None;
    while written < bytes.len() {
        if stop.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Session audio stopped",
            ));
        }
        let clock = now();
        deadline += watch.look(clock).saturating_sub(BUS_UNWATCHED_AFTER);
        if clock >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Session audio output stopped accepting PCM",
            ));
        }
        // Refresh controls from RAW input before every attempt. Already written
        // bytes are immutable; a mute during pressure cannot release queued
        // unmuted speech when the reader resumes. Finish any partially written
        // stereo frame before changing controls so the stream stays well-formed.
        let replace_from = written.div_ceil(8) * 8;
        if draining.load(Ordering::Acquire) {
            bytes[replace_from..].fill(0);
            silent_from.get_or_insert(replace_from / 8);
        } else if clock.duration_since(started) >= kept_for {
            bytes[replace_from..].fill(0);
            stale_from.get_or_insert(replace_from / 8);
        } else {
            render(replace_from / 4, bytes);
        }
        match file.write(&bytes[written..]) {
            Ok(0) => {}
            Ok(count) => {
                written += count;
                continue;
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
        wait();
    }
    decoded.clear();
    decoded.extend(
        bytes
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().expect("complete PCM sample"))),
    );
    Ok(WrittenChunk {
        stale_from,
        silent_from,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        MICROPHONE_SILENCE_FLOOR, MICROPHONE_SILENCE_HOLD, MicrophoneSilenceVerdict,
        MicrophoneSilenceWatchdog, ReferenceHearing,
    };

    /// Feeds the watchdog `seconds` of eligible chunks at `peak`, returning
    /// the verdicts it raised. No reference answers, as off Windows.
    fn feed(
        watchdog: &mut MicrophoneSilenceWatchdog,
        peak: f32,
        seconds: f64,
        eligible: bool,
    ) -> Vec<MicrophoneSilenceVerdict> {
        feed_hearing(watchdog, peak, seconds, eligible, ReferenceHearing::Unknown)
    }

    /// [`feed`] with WASAPI's reference answering `hearing` throughout.
    fn feed_hearing(
        watchdog: &mut MicrophoneSilenceWatchdog,
        peak: f32,
        seconds: f64,
        eligible: bool,
        hearing: ReferenceHearing,
    ) -> Vec<MicrophoneSilenceVerdict> {
        let chunks = (seconds * f64::from(super::NATIVE_AUDIO_SAMPLE_RATE)
            / super::CHUNK_FRAMES as f64)
            .round() as usize;
        (0..chunks)
            .filter_map(|chunk| {
                let frames = super::CHUNK_FRAMES as u64;
                watchdog.observe(peak, frames, eligible, chunk as u64 * frames, |_| hearing)
            })
            .collect()
    }

    #[test]
    fn a_muted_microphone_swap_drops_the_old_reader_before_unmute() {
        use super::sync_microphone_reference;
        use std::sync::Arc;

        let mut reference = None;
        let reader = Arc::new(());
        let retired = Arc::downgrade(&reader);
        sync_microphone_reference(&mut reference, Some(1), true, || Some(reader));
        sync_microphone_reference(&mut reference, Some(1), false, || panic!("still owns A"));
        assert!(retired.upgrade().is_some());

        sync_microphone_reference(&mut reference, Some(2), false, || panic!("B is muted"));
        assert!(retired.upgrade().is_none());
        assert!(reference.is_none());

        sync_microphone_reference(&mut reference, Some(2), true, || Some(Arc::new(())));
        assert_eq!(
            reference.as_ref().map(|(generation, _)| *generation),
            Some(2)
        );
        sync_microphone_reference(&mut reference, None, false, || panic!("bus stopped"));
        assert!(reference.is_none());
    }

    /// A C920 in a quiet room sits at one 16-bit step through DirectShow and
    /// WASAPI alike: no report while WASAPI hears nothing either. Sound only
    /// WASAPI hears is reported at once, with the whole run's length; no
    /// answer from WASAPI judges as before.
    #[test]
    fn silence_watchdog_asks_wasapi_before_calling_a_quiet_room_silent() {
        let lsb = 1.0 / 32_768.0;
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        // The microphone has carried the room this session (Q229).
        assert!(feed(&mut watchdog, 0.01, 1.0, true).is_empty());
        assert!(feed_hearing(&mut watchdog, lsb, 30.0, true, ReferenceHearing::Quiet).is_empty());
        assert!(!watchdog.is_silent());
        // WASAPI hears a word the recording does not: reported, once.
        let verdicts = feed_hearing(&mut watchdog, lsb, 0.1, true, ReferenceHearing::Sound);
        assert_eq!(verdicts.len(), 1, "{verdicts:?}");
        assert!(matches!(
            verdicts[0],
            MicrophoneSilenceVerdict::Silent { silent_ms } if silent_ms >= 30_000
        ));
        assert!(watchdog.is_silent());
        // A quiet room after the report keeps it: only captured sound ends it.
        assert!(feed_hearing(&mut watchdog, lsb, 5.0, true, ReferenceHearing::Quiet).is_empty());
        assert!(watchdog.is_silent());
        assert_eq!(feed(&mut watchdog, 0.01, 0.6, true).len(), 1);
        assert!(!watchdog.is_silent());
        // A mute switch (exact zeros through WASAPI too) is reported after
        // the usual hold: it is the silence the report names.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        assert_eq!(
            feed_hearing(&mut watchdog, 0.0, 3.2, true, ReferenceHearing::Zero).len(),
            1
        );
        assert!(watchdog.is_silent());
        // A reference that stopped answering leaves the watchdog to judge
        // alone, after the usual hold.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        let hold = MICROPHONE_SILENCE_HOLD.as_secs_f64();
        assert!(
            feed_hearing(
                &mut watchdog,
                lsb,
                hold - 0.1,
                true,
                ReferenceHearing::Unknown
            )
            .is_empty()
        );
        assert_eq!(
            feed_hearing(&mut watchdog, lsb, 0.2, true, ReferenceHearing::Unknown).len(),
            1
        );
        // The reference is only asked once a run could be reported.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        let mut asked = 0;
        for chunk in 0..10 {
            let frames = super::CHUNK_FRAMES as u64;
            watchdog.observe(lsb, frames, true, chunk * frames, |_| {
                asked += 1;
                ReferenceHearing::Quiet
            });
        }
        assert_eq!(asked, 0);
    }

    /// Q229 (owner: "mitigate"): faint hiss that WASAPI also hears as a quiet
    /// room hides the report only after this microphone has carried real
    /// sound in this session. Before the first real sound it still warns, so
    /// a microphone muted at the source from the start is caught.
    #[test]
    fn quiet_hiss_before_the_first_real_sound_still_warns() {
        let lsb = 1.0 / 32_768.0;
        let hold = MICROPHONE_SILENCE_HOLD.as_secs_f64();
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert!(!watchdog.heard_sound());
        assert!(
            feed_hearing(
                &mut watchdog,
                lsb,
                hold - 0.1,
                true,
                ReferenceHearing::Quiet
            )
            .is_empty()
        );
        assert_eq!(
            feed_hearing(&mut watchdog, lsb, 0.2, true, ReferenceHearing::Quiet),
            vec![MicrophoneSilenceVerdict::Silent { silent_ms: 3_000 }]
        );
        assert!(watchdog.is_silent());
        // A click is not the microphone carrying sound: still not heard.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert!(feed(&mut watchdog, 0.3, 0.1, true).is_empty());
        assert!(!watchdog.heard_sound());
        assert_eq!(
            feed_hearing(
                &mut watchdog,
                lsb,
                hold + 0.1,
                true,
                ReferenceHearing::Quiet
            )
            .len(),
            1
        );
    }

    #[test]
    fn quiet_hiss_after_real_sound_does_not_warn() {
        let lsb = 1.0 / 32_768.0;
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        // Speech with gaps: the sound need not come in one run.
        for _ in 0..3 {
            assert!(feed(&mut watchdog, 0.2, 0.2, true).is_empty());
            assert!(feed(&mut watchdog, lsb, 0.3, true).is_empty());
        }
        assert!(watchdog.heard_sound());
        assert!(feed_hearing(&mut watchdog, lsb, 30.0, true, ReferenceHearing::Quiet).is_empty());
        assert!(!watchdog.is_silent());
        // Muted chunks are ineligible and keep what was heard: the same
        // microphone unmuted into a quiet room still does not warn.
        assert!(feed(&mut watchdog, 0.0, 5.0, false).is_empty());
        watchdog.select_microphone(Some(1));
        assert!(watchdog.heard_sound());
        assert!(feed_hearing(&mut watchdog, lsb, 30.0, true, ReferenceHearing::Quiet).is_empty());
        assert!(!watchdog.is_silent());
    }

    #[test]
    fn true_zeros_always_warn_before_and_after_real_sound() {
        let hold = MICROPHONE_SILENCE_HOLD.as_secs_f64();
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert_eq!(
            feed_hearing(&mut watchdog, 0.0, hold + 0.1, true, ReferenceHearing::Zero).len(),
            1
        );
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert!(feed(&mut watchdog, 0.2, 1.0, true).is_empty());
        assert!(watchdog.heard_sound());
        // Windows mute or a privacy block: exact zeros through WASAPI too.
        assert_eq!(
            feed_hearing(&mut watchdog, 0.0, hold + 0.1, true, ReferenceHearing::Zero),
            vec![MicrophoneSilenceVerdict::Silent { silent_ms: 3_000 }]
        );
        // And with no reference at all (off Windows), as before.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        assert!(feed(&mut watchdog, 0.2, 1.0, true).is_empty());
        assert_eq!(feed(&mut watchdog, 0.0, hold + 0.1, true).len(), 1);
    }

    /// What a microphone carried belongs to that microphone in that session:
    /// a switch (a new capture generation, also back to the same device) and
    /// a new session (a new bus, a new watchdog) start without it.
    #[test]
    fn heard_sound_resets_per_microphone_switch_and_per_session() {
        let lsb = 1.0 / 32_768.0;
        let hold = MICROPHONE_SILENCE_HOLD.as_secs_f64();
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert!(feed(&mut watchdog, 0.2, 1.0, true).is_empty());
        assert!(watchdog.heard_sound());
        // Switched to another microphone: its hiss warns again.
        watchdog.select_microphone(Some(2));
        assert!(!watchdog.heard_sound());
        assert_eq!(
            feed_hearing(
                &mut watchdog,
                lsb,
                hold + 0.1,
                true,
                ReferenceHearing::Quiet
            )
            .len(),
            1
        );
        // None, then the first microphone again: a new generation, not heard.
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        watchdog.select_microphone(Some(1));
        assert!(feed(&mut watchdog, 0.2, 1.0, true).is_empty());
        watchdog.select_microphone(None);
        watchdog.select_microphone(Some(3));
        assert!(!watchdog.heard_sound());
        assert_eq!(
            feed_hearing(
                &mut watchdog,
                lsb,
                hold + 0.1,
                true,
                ReferenceHearing::Quiet
            )
            .len(),
            1
        );
        // A new session starts with a new watchdog: nothing heard.
        let watchdog = MicrophoneSilenceWatchdog::default();
        assert!(!watchdog.heard_sound());
    }

    /// Issue 1064: a 1-LSB DirectShow microphone (-90 dBFS) is reported after
    /// the hold, once, and the report ends once sound has held.
    #[test]
    fn silence_watchdog_reports_digital_silence_after_the_hold_and_recovers() {
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        let lsb = 1.0 / 32_768.0;
        let hold = MICROPHONE_SILENCE_HOLD.as_secs_f64();
        assert!(feed(&mut watchdog, lsb, hold - 0.1, true).is_empty());
        assert!(!watchdog.is_silent());
        assert_eq!(
            feed(&mut watchdog, lsb, 0.2, true),
            vec![MicrophoneSilenceVerdict::Silent { silent_ms: 3_000 }]
        );
        assert!(watchdog.is_silent());
        // Silence goes on: reported once, never again.
        assert!(feed(&mut watchdog, lsb, 10.0, true).is_empty());
        // A click is not sound coming back.
        assert!(feed(&mut watchdog, 0.3, 0.1, true).is_empty());
        assert!(feed(&mut watchdog, lsb, 1.0, true).is_empty());
        assert!(watchdog.is_silent());
        // Half a second of the room is.
        let verdicts = feed(&mut watchdog, 0.01, 0.6, true);
        assert_eq!(verdicts.len(), 1, "{verdicts:?}");
        assert!(matches!(
            verdicts[0],
            MicrophoneSilenceVerdict::Recovered { silent_ms } if silent_ms >= 14_000
        ));
        assert!(!watchdog.is_silent());
        // And it can be reported again after another hold.
        assert_eq!(feed(&mut watchdog, 0.0, hold + 0.1, true).len(), 1);
    }

    /// A quiet room is not digital silence: its floor sits above -80 dBFS.
    #[test]
    fn silence_watchdog_ignores_a_quiet_room() {
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        // -70 dBFS: a very quiet room, well under the meter's floor.
        let quiet = 3.2e-4;
        assert!(quiet > MICROPHONE_SILENCE_FLOOR);
        assert!(feed(&mut watchdog, quiet, 30.0, true).is_empty());
        assert!(!watchdog.is_silent());
        // Alternating near-silence and room noise never accumulates a hold.
        for _ in 0..20 {
            assert!(feed(&mut watchdog, 0.0, 2.0, true).is_empty());
            assert!(feed(&mut watchdog, quiet, 0.05, true).is_empty());
        }
        assert!(!watchdog.is_silent());
    }

    /// A mute, no microphone, a lost input or a draining bus are ineligible:
    /// they neither raise the report nor end it.
    #[test]
    fn silence_watchdog_skips_ineligible_chunks_and_timeline_fill() {
        let mut watchdog = MicrophoneSilenceWatchdog::default();
        assert!(feed(&mut watchdog, 0.0, 60.0, false).is_empty());
        assert!(!watchdog.is_silent());
        // Timeline fill (no captured frames) counts for nothing either way.
        for _ in 0..1_000 {
            assert_eq!(
                watchdog.observe(0.0, 0, true, 0, |_| ReferenceHearing::Unknown),
                None
            );
        }
        assert!(!watchdog.is_silent());
        // A mute in the middle of a run restarts the hold.
        assert!(feed(&mut watchdog, 0.0, 2.0, true).is_empty());
        assert!(feed(&mut watchdog, 0.0, 1.0, false).is_empty());
        assert!(feed(&mut watchdog, 0.0, 2.0, true).is_empty());
        assert_eq!(feed(&mut watchdog, 0.0, 1.1, true).len(), 1);
        assert!(watchdog.is_silent());
        // A mute while reported silent keeps the report: unmuting into the
        // same silence raises nothing new, and the mute never "recovers" it.
        assert!(feed(&mut watchdog, 0.0, 5.0, false).is_empty());
        assert!(watchdog.is_silent());
        assert!(feed(&mut watchdog, 0.0, 5.0, true).is_empty());
        assert!(watchdog.is_silent());
    }

    #[test]
    fn captured_peak_reads_captured_frames_only() {
        let raw = super::RenderedPcm {
            samples: vec![0.5, -0.5, 0.0, 0.0, 0.0, 0.25],
            captured: vec![false, true, true],
        };
        assert_eq!(super::captured_peak(&raw), (0.25, 2));
        let fill = super::RenderedPcm {
            samples: vec![0.9, 0.9],
            captured: vec![false],
        };
        assert_eq!(super::captured_peak(&fill), (0.0, 0));
    }

    #[test]
    fn capture_health_ignores_preroll_stale_invalid_and_duplicate_packets() {
        let now = Instant::now();
        let epoch = now - Duration::from_millis(100);
        let (sender, receiver) = mpsc::channel();
        let mut valid = frame(0.0, 480);
        valid.timestamp_micros = 1_000_000;
        valid.captured_at = now;
        let mut preroll = valid.clone();
        preroll.captured_at = epoch - Duration::from_millis(1);
        preroll.samples.fill(0.9);
        let mut stale = preroll.clone();
        stale.captured_at = now - MAX_FRAME_AGE - Duration::from_secs(1);
        let mut invalid = valid.clone();
        invalid.samples[0] = f32::NAN;
        let mut duplicate = valid.clone();
        duplicate.samples.fill(0.9);
        for packet in [preroll, stale, invalid, valid, duplicate] {
            sender.send(packet).unwrap();
        }
        let mut timeline = AudioTimeline::new();
        let stats = AudioCaptureStats::default();
        let totals = AudioCaptureStats::default();
        ingest_pending(
            &mut EarlySound::default(),
            &receiver,
            &mut timeline,
            &mut None,
            0,
            Placement {
                epoch,
                playout_delay: PLAYOUT_DELAY,
                output_behind: false,
                backlog_frames: 0,
                late_start: false,
            },
            &unmuted(),
            || 0,
            &stats,
            &totals,
            &mut SourceActivity::new(now),
        );
        assert_eq!(stats.received_capture_frames(), 480);
        assert_eq!(stats.capture_session_peak(), 0.0);
        assert_eq!(totals.received_capture_frames(), 480);
        assert_eq!(totals.capture_session_peak(), 0.0);
    }

    #[test]
    fn arriving_microphone_frames_rejected_by_timeline_are_not_callback_loss() {
        let now = Instant::now();
        let old = now - Duration::from_secs(3);
        let (sender, receiver) = mpsc::channel();
        sender
            .send(AudioFrame {
                timestamp_micros: 1,
                captured_within: None,
                captured_at: now,
                sample_rate: 48000,
                channels: 2,
                samples: vec![0.25; 960],
            })
            .unwrap();
        let mut timeline = AudioTimeline::new();
        let mut clock = None;
        let stats = AudioCaptureStats::default();
        let mut activity = SourceActivity {
            arrival: old,
            live: old,
            placed: old,
        };
        // A bus that never kept pace (plan 070's old epoch): the refusal is
        // the timeline's, never excused as a stalled output. The room of a
        // late start (W242) does not reach that far either.
        assert!(!ingest_pending(
            &mut EarlySound::default(),
            &receiver,
            &mut timeline,
            &mut clock,
            0,
            Placement {
                epoch: now - Duration::from_secs(9),
                playout_delay: PLAYOUT_DELAY,
                output_behind: false,
                backlog_frames: LATE_START_FRAMES,
                late_start: false,
            },
            &unmuted(),
            || 0,
            &stats,
            &AudioCaptureStats::default(),
            &mut activity,
        ));
        assert_eq!(stats.received_capture_frames(), 480);
        assert_eq!(stats.capture_session_peak(), 0.25);
        assert_eq!(stats.captured_frames(), 0);
        assert_eq!(timeline.losses().dropped_ahead_of_cap, 480);
        assert_eq!(timeline.losses().dropped_output_behind, 0);
        assert_eq!(activity.placed, old);
        assert_eq!(activity.live, old);
        assert!(activity.arrival >= now);
        assert_eq!(
            microphone_loss_reason(
                false,
                Duration::ZERO,
                Duration::from_secs(3),
                Duration::from_secs(2)
            ),
            Some(SourceLossReason::TimelineRejected)
        );
        assert_eq!(
            microphone_loss_reason(true, Duration::ZERO, Duration::ZERO, Duration::from_secs(2)),
            Some(SourceLossReason::CaptureStopped)
        );
        assert_eq!(
            microphone_loss_reason(
                false,
                Duration::from_secs(3),
                Duration::from_secs(3),
                Duration::from_secs(2)
            ),
            Some(SourceLossReason::CaptureStopped)
        );
        assert_eq!(
            microphone_loss_reason(
                false,
                Duration::ZERO,
                Duration::ZERO,
                Duration::from_secs(2)
            ),
            None
        );
    }

    /// Only silence makes a microphone loss terminal. A source whose buffers keep
    /// arriving but cannot be placed stays open (plan 076): however fresh the
    /// arrivals, the loss is `TimelineRejected`, never `CaptureStopped`, and the
    /// bus keeps the receiver. `brief_native_audio_gap_recovers_but_confirmed_stall_
    /// is_source_loss` (audio.rs) depends on exactly this: it sends nothing while it
    /// waits for the input to be given up (Linux CI run 46223001492, #2601: probe
    /// frames kept a `TimelineRejected` input open for good).
    #[test]
    fn only_silence_makes_a_microphone_loss_terminal() {
        let timeout = Duration::from_secs(1);
        let placement_stale = Duration::from_secs(5);
        for arrival_age in [
            Duration::ZERO,
            Duration::from_millis(5),
            Duration::from_millis(250),
            Duration::from_millis(999),
        ] {
            assert_eq!(
                microphone_loss_reason(false, arrival_age, placement_stale, timeout),
                Some(SourceLossReason::TimelineRejected),
                "an arrival {arrival_age:?} ago keeps the input open"
            );
        }
        // Nothing arrived for the whole timeout: the capture stopped, for good.
        for arrival_age in [
            timeout,
            timeout + Duration::from_millis(1),
            Duration::from_secs(9),
        ] {
            assert_eq!(
                microphone_loss_reason(false, arrival_age, placement_stale, timeout),
                Some(SourceLossReason::CaptureStopped),
                "silence for {arrival_age:?} is terminal"
            );
        }
        // And a disconnected producer is terminal at once, whatever arrived last.
        assert_eq!(
            microphone_loss_reason(true, Duration::ZERO, Duration::ZERO, timeout),
            Some(SourceLossReason::CaptureStopped)
        );
    }

    /// #3214: a microphone loss reads why its capture stopped from the
    /// capture's stop-cause slot, so the managed producer keeps the slot.
    #[test]
    fn a_managed_producer_keeps_its_capture_stop_cause_for_the_loss_reason() {
        let (_frames, receiver) = mpsc::channel();
        let failure: ProducerFailure = Arc::new(std::sync::Mutex::new(None));
        let source = ProducerSource::system(
            "microphone:windows-dshow:00".into(),
            "Desk Mic".into(),
            receiver,
            Arc::new(AudioCaptureStats::default()),
            failure.clone(),
            Box::new(()),
        );
        let (stop, _stopped) = mpsc::channel();
        let (_guard, completion) = completion_channel();
        let (managed, _owner) = source.into_managed(stop, completion);
        assert_eq!(managed.stop_reason(), None);
        *failure.lock().unwrap() = Some("PCM is ahead of its capture clock".into());
        assert_eq!(
            managed.stop_reason().as_deref(),
            Some("PCM is ahead of its capture clock")
        );
    }

    /// #3214 review: a capture worker's loss reason is its stop cause, never
    /// the FFmpeg diagnostic that led its failure slot while PCM kept flowing.
    #[test]
    fn a_worker_loss_reason_is_its_stop_cause_not_an_earlier_diagnostic() {
        let (_frames, receiver) = mpsc::channel();
        let failure: ProducerFailure = Arc::new(std::sync::Mutex::new(Some(
            "[dshow @ 0x1] Error opening <device>".into(),
        )));
        let stop_cause: ProducerFailure = Arc::new(std::sync::Mutex::new(None));
        let source = ProducerSource::worker(
            "microphone:windows-dshow:00".into(),
            crate::audio_capture_adapter::CapturedInput {
                device_name: "Desk Mic".into(),
                receiver,
                stats: Arc::new(AudioCaptureStats::default()),
                owner: Box::new(()),
                failure: failure.clone(),
                stop_cause: stop_cause.clone(),
                stderr_tail: Arc::new(std::sync::Mutex::new(
                    crate::audio_capture_adapter::WorkerStderrTail::new(Vec::new()),
                )),
            },
        );
        let (stop, _stopped) = mpsc::channel();
        let (_guard, completion) = completion_channel();
        let (managed, _owner) = source.into_managed(stop, completion);
        assert_eq!(managed.stop_reason(), None);
        *stop_cause.lock().unwrap() = Some("Capture PCM contains a non-finite sample".into());
        assert_eq!(
            managed.stop_reason().as_deref(),
            Some("Capture PCM contains a non-finite sample")
        );
    }

    #[test]
    fn incident_worker_failure_requires_debug_build_and_both_opt_ins() {
        assert!(!super::incident_worker_open_failure_enabled(
            false,
            Some("1"),
            Some("1")
        ));
        assert!(!super::incident_worker_open_failure_enabled(
            true,
            None,
            Some("1")
        ));
        assert!(!super::incident_worker_open_failure_enabled(
            true,
            Some("1"),
            None
        ));
        assert!(super::incident_worker_open_failure_enabled(
            true,
            Some("1"),
            Some("1")
        ));
    }

    use super::*;
    use std::time::Instant;

    fn frame(value: f32, count: usize) -> AudioFrame {
        AudioFrame {
            timestamp_micros: 0,
            captured_within: None,
            captured_at: Instant::now(),
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples: vec![value; count * 2],
        }
    }

    /// One microphone through the clock and the timeline, two seconds long,
    /// with the bus's passes and the driver's callbacks at their own times.
    struct Heard {
        delay_frames: u64,
        placed: u64,
        cut: u64,
        /// Frames missing after the first one, as the chunk (or the noise
        /// reduction ahead of it) was read.
        holes: u64,
    }

    fn hear(
        reported_ms: u64,
        buffer: usize,
        denoise: bool,
        with_room: bool,
        phase_ms: u64,
    ) -> Heard {
        let epoch = Instant::now();
        let age = Duration::from_millis(reported_ms.min(250)) + frame(0.0, buffer).duration();
        let room = MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, 0, denoise);
        let delay_frames = if with_room {
            room.delay_frames_for(age)
        } else {
            0
        };
        let ahead = if denoise {
            crate::microphone_denoise::DELAY_SAMPLES as u64
        } else {
            0
        };
        let mut timeline = AudioTimeline::new();
        let mut clock = None;
        let mut heard = Heard {
            delay_frames,
            placed: 0,
            cut: 0,
            holes: 0,
        };
        let mut callback = 0_u64;
        for pass in 1..=230_u64 {
            let at = epoch + SYSTEM_AUDIO_PLAYOUT_DELAY + CHUNK_DURATION * pass as u32;
            loop {
                let done = (callback + 1) * buffer as u64;
                // `phase_ms` off the bus's own 10 ms grid.
                let callback_at = epoch
                    + Duration::from_millis(300 + phase_ms)
                    + Duration::from_micros(done * 1_000_000 / 48_000);
                if callback_at > at {
                    break;
                }
                let mut packet = frame(0.25, buffer);
                packet.timestamp_micros = callback * buffer as u64 * 1_000_000 / 48_000;
                packet.captured_at = crate::audio::compensate_capture_instant(
                    callback_at,
                    Duration::from_millis(reported_ms),
                );
                let clock = clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                clock.follow_delay(delay_frames);
                let (start, frames) = clock.interval(&packet).unwrap();
                timeline.push_outcome_at(
                    0,
                    start,
                    resample_frame(packet, frames),
                    Backlog::default(),
                );
                callback += 1;
            }
            let read = timeline.peek_source(timeline.cursor() + ahead, None);
            for captured in read.captured {
                if captured {
                    heard.placed += 1;
                } else if heard.placed > 0 {
                    heard.holes += 1;
                }
            }
            timeline.render_with_provenance();
        }
        heard.cut = timeline.losses().discarded_overlap;
        heard
    }

    /// A Mac microphone's buffers are stamped back by the input latency its
    /// driver reports. One that reports a great deal (or nonsense) must not
    /// land behind the mix's cursor: every buffer was dropped and the whole
    /// recording silent, with nothing to re-anchor to.
    #[test]
    fn a_microphone_that_reports_a_long_latency_is_still_heard() {
        for denoise in [false, true] {
            for buffer in [128, 480, 512, 1_024] {
                for (phase_ms, reported) in (0..=250)
                    .step_by(10)
                    .chain([114, 116, 134, 136, 149, 151, 5_000])
                    .flat_map(|reported| [0, 3, 5, 9].map(|phase_ms| (phase_ms, reported)))
                {
                    let heard = hear(reported, buffer, denoise, true, phase_ms);
                    assert!(
                        heard.placed > 48_000 && heard.cut == 0 && heard.holes == 0,
                        "{reported} ms, {buffer} frames, denoise {denoise}, phase {phase_ms}: \
                         placed {}, cut {}, holes {}",
                        heard.placed,
                        heard.cut,
                        heard.holes
                    );
                }
            }
        }
        // The fault: without the room the same microphone is silent.
        assert_eq!(hear(165, 480, false, false, 3).placed, 0);
        assert_eq!(hear(145, 480, true, false, 3).placed, 0);
        // And one that fits is whole without it, so it needs no change.
        let fits = hear(135, 480, false, false, 3);
        assert!(fits.placed > 48_000 && fits.cut == 0 && fits.holes == 0);
    }

    /// FFmpeg stamps a Linux microphone's sound back by what PulseAudio
    /// reports. A take that starts 1.5 s after the microphone opened must hold
    /// it, whole, also when that steadily is more than the mix waits.
    #[test]
    fn a_linux_microphone_that_steadily_reports_a_long_latency_is_heard() {
        let mut lossy = Vec::new();
        for latency_ms in [20, 80, 130, 150, 200, 240, 300, 400] {
            let start = Instant::now();
            let (frames, _) =
                crate::audio_capture_adapter::tests::steady_pulse_microphone(start, 400, |_| {
                    latency_ms
                });
            let epoch = start + Duration::from_millis(2_507);
            let room = MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, 0, false);
            let mut timeline = AudioTimeline::new();
            let mut clock = None;
            let mut frames = frames.into_iter().peekable();
            let (mut placed, mut holes) = (0, 0);
            for pass in 1..=200_u32 {
                let at = epoch + SYSTEM_AUDIO_PLAYOUT_DELAY + CHUNK_DURATION * pass;
                while let Some((_, packet, age)) = frames.next_if(|(arrived, ..)| *arrived <= at) {
                    let trimmed = crate::audio::trim_audio_frame_before_epoch(packet, epoch);
                    let Some(packet) = trimmed.frame else {
                        continue;
                    };
                    let clock = clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                    clock.follow_delay(room.delay_frames_for(age));
                    let (start, frames) = clock.interval(&packet).unwrap();
                    timeline.push_outcome_at(
                        0,
                        start,
                        resample_frame(packet, frames),
                        Backlog::default(),
                    );
                }
                for captured in timeline.render_with_provenance().captured {
                    if captured {
                        placed += 1;
                    } else if placed > 0 {
                        holes += 1;
                    }
                }
            }
            if placed < 48_000 || holes > 0 {
                lossy.push((latency_ms, placed, holes));
            }
        }
        assert_eq!(lossy, [], "(ms reported, samples placed, missing)");
    }

    /// A microphone moves only by what does not fit: in time up to the edge,
    /// and past it later by exactly the milliseconds past it.
    #[test]
    fn a_microphone_is_placed_later_only_by_what_does_not_fit() {
        for denoise in [false, true] {
            for buffer in [128, 480, 512, 1_024] {
                let room = MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, 0, denoise);
                for reported in (0..=80).map(Duration::from_millis) {
                    let age = reported + frame(0.0, buffer).duration();
                    assert_eq!(
                        room.delay_frames_for(age),
                        0,
                        "{reported:?}, {buffer} frames"
                    );
                }
            }
        }
        // 150 ms of wait, less a 10 ms buffer and 5 ms to spare, and the 20 ms
        // noise reduction reads ahead.
        for (denoise, edge) in [(false, 135), (true, 115)] {
            for (reported, later_ms) in [
                (edge - 1, 0),
                (edge, 0),
                (edge + 1, 1),
                (edge + 2, 2),
                (250, 250 - edge),
                (5_000, 250 - edge),
            ] {
                assert_eq!(
                    hear(reported, 480, denoise, true, 3).delay_frames,
                    later_ms * 48,
                    "{reported} ms reported, denoise {denoise}"
                );
            }
        }
        // A positive microphone offset is room already: only the rest is added.
        let room =
            |delay_frames| MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, delay_frames, false);
        let age = Duration::from_millis(200);
        assert_eq!(room(0).delay_frames_for(age), 55 * 48);
        assert_eq!(room(20 * 48).delay_frames_for(age), 55 * 48);
        assert_eq!(room(100 * 48).delay_frames_for(age), 100 * 48);
        // A capture that doesn't say (Windows, Linux) keeps its delay.
        assert_eq!(room(7).delay_frames_for(Duration::ZERO), 7);
    }

    /// The delay is asked for once a frame is taken in, never before: the
    /// capture tells its age just before it hands over its first frame.
    #[test]
    fn the_microphone_delay_is_read_with_each_frame_it_is_for() {
        let now = Instant::now();
        let epoch = now - Duration::from_millis(500);
        let (sender, receiver) = mpsc::channel();
        for (index, ago_ms) in [(0, 100), (1, 90)] {
            let mut packet = frame(0.25, 480);
            packet.timestamp_micros = index * 10_000;
            packet.captured_at = now - Duration::from_millis(ago_ms);
            sender.send(packet).unwrap();
        }
        let asked = std::cell::Cell::new(0);
        let mut timeline = AudioTimeline::new();
        timeline.cursor = 350 * 48;
        ingest_pending(
            &mut EarlySound::default(),
            &receiver,
            &mut timeline,
            &mut None,
            0,
            Placement {
                epoch,
                playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                output_behind: false,
                backlog_frames: OUTPUT_BACKLOG_FRAMES,
                late_start: false,
            },
            &unmuted(),
            || {
                asked.set(asked.get() + 1);
                if asked.get() == 1 { 0 } else { 65 * 48 }
            },
            &AudioCaptureStats::default(),
            &AudioCaptureStats::default(),
            &mut SourceActivity::new(now),
        );
        assert_eq!(asked.get(), 2, "once for each frame, and not without one");
        let starts: Vec<_> = timeline.packets.iter().map(|packet| packet.start).collect();
        assert_eq!(starts, [390 * 48, (400 + 65) * 48]);
    }

    /// A delay that is no longer needed goes away without a click: every buffer
    /// starts where the last one ended and the tone in them runs on.
    #[test]
    fn a_microphone_delay_glides_back_without_a_click_or_a_gap() {
        for (packet_frames, late_ms) in [(64, 65), (480, 65), (480, 85), (512, 65), (1_024, 355)] {
            let epoch = Instant::now();
            let late = late_ms * 48;
            let tone =
                |sample: usize| ((sample % 48) as f32 / 48.0 * std::f32::consts::TAU).sin() * 0.5;
            let mut clock: Option<SourceClock> = None;
            let (mut next, mut last, mut widest_step) = (late, None::<f32>, 0.0_f32);
            let mut back_after = None;
            for n in 0..6_000 {
                let from = n * packet_frames;
                let end = Duration::from_secs_f64((from + packet_frames) as f64 / 48_000.0);
                let mut packet = frame(0.0, packet_frames);
                packet.timestamp_micros = (from as f64 / 0.048).round() as u64;
                packet.captured_at = epoch + end;
                for (index, pair) in packet.samples.chunks_mut(2).enumerate() {
                    pair.fill(tone(from + index));
                }
                let clock = clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                // Late for the first ten buffers, then no longer.
                clock.follow_delay(if n < 10 { late as u64 } else { 0 });
                let (start, frames) = clock.interval(&packet).unwrap();
                assert_eq!(start, next as u64, "buffer {n} follows the last one");
                next += frames;
                let packet = resample_frame(packet, frames);
                assert_eq!(packet.frame_count(), frames);
                for pair in packet.samples.chunks(2) {
                    let step = last.map_or(0.0, |last| (pair[0] - last).abs());
                    widest_step = widest_step.max(step);
                    last = Some(pair[0]);
                }
                if back_after.is_none() && next == from + packet_frames {
                    back_after = Some(end.as_secs_f64());
                }
            }
            // On time again, soon and for good.
            let expected = late_ms as f64 / 1_000.0 * DELAY_GLIDE as f64;
            let back_after = back_after.expect("back on time");
            assert!(
                back_after < expected * 1.1 + 0.3,
                "{late_ms} ms were back after {back_after} s"
            );
            assert_eq!(next, 6_000 * packet_frames);
            // The tone's own widest step, 0.8% faster.
            let own = std::f32::consts::TAU / 48.0 * 0.5;
            assert!(widest_step < own * 1.02, "a step of {widest_step}");
        }
    }

    /// A normal microphone on a computer that is evenly slow for the first half
    /// second passes for a slow one. It must not stay late for the take: 5 s
    /// after the computer caught up it glides back, and nothing is lost.
    #[test]
    fn a_busy_start_does_not_leave_a_linux_microphone_late() {
        for (busy_ms, denoise, late_ms) in [(200, false, 65), (200, true, 85), (400, false, 265)] {
            // The first 60 packets are the busy ones; 60 s in all.
            let start = Instant::now();
            let (frames, _) =
                crate::audio_capture_adapter::tests::steady_pulse_microphone(start, 6_000, |n| {
                    if n < 60 { busy_ms } else { 20 }
                });
            let epoch = start + Duration::from_millis(2_000 - busy_ms);
            let room = MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, 0, denoise);
            let mut timeline = AudioTimeline::new();
            let mut clock = None;
            let mut frames = frames.into_iter().peekable();
            let (mut placed, mut holes, mut cut) = (0, 0, 0);
            // How much later than its picture each packet is, when it came.
            let mut late = Vec::new();
            for pass in 1..=5_900_u32 {
                let at = epoch + SYSTEM_AUDIO_PLAYOUT_DELAY + CHUNK_DURATION * pass;
                while let Some((arrived, packet, age)) =
                    frames.next_if(|(arrived, ..)| *arrived <= at)
                {
                    let trimmed = crate::audio::trim_audio_frame_before_epoch(packet, epoch);
                    let Some(packet) = trimmed.frame else {
                        continue;
                    };
                    let captured = packet.captured_at - packet.duration();
                    let captured = captured.saturating_duration_since(epoch).as_secs_f64() * 48.0e3;
                    let clock = clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                    clock.follow_delay(room.delay_frames_for(age));
                    let (from, frames) = clock.interval(&packet).unwrap();
                    let outcome = timeline.push_outcome_at(
                        0,
                        from,
                        resample_frame(packet, frames),
                        Backlog::default(),
                    );
                    if placed > 0 && outcome != PushOutcome::Placed {
                        cut += 1;
                    }
                    let seconds = (arrived - start).as_secs_f64() - 1.0;
                    late.push((seconds, (from as f64 - captured) / 48.0));
                }
                for captured in timeline.render_with_provenance().captured {
                    if captured {
                        placed += 1;
                    } else if placed > 0 {
                        holes += 1;
                    }
                }
            }
            let case = format!("{busy_ms} ms busy, noise reduction {denoise}");
            assert_eq!((holes, cut), (0, 0), "{case}: samples missing, buffers cut");
            assert!(placed > 58 * 48_000, "{case}: {placed} samples placed");
            let most = late.iter().map(|(_, late)| *late).fold(0.0, f64::max);
            assert!(
                (most - late_ms as f64).abs() < 1.0,
                "{case}: {most} ms late"
            );
            // Half a second busy, 5 s to be sure, and the glide.
            let glide = late_ms as f64 / 1_000.0 * DELAY_GLIDE as f64;
            let still_late = late
                .iter()
                .find(|(seconds, late)| *seconds > 6.5 + glide * 1.05 && late.abs() > 1.0);
            assert_eq!(still_late, None, "{case}: (seconds in, ms late)");
        }
    }

    /// Plan 257 S1: a trailing output keeps on-time capture on Linux (the
    /// raw bridge's FFmpeg holds the cursor back for as long as its encode
    /// runs below realtime) and refuses capture ahead of the wall clock.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_trailing_output_queues_on_time_capture_up_to_the_backlog() {
        let mut timeline = AudioTimeline::new();
        // The cursor is at 0 while the wall clock says 6 s.
        let wall_cursor = 6 * 48_000;
        let backlog = |wall_cursor| Backlog {
            wall_cursor,
            frames: OUTPUT_BACKLOG_FRAMES,
        };
        assert_eq!(
            timeline.push_outcome_at(0, wall_cursor - 480, frame(0.4, 480), backlog(wall_cursor)),
            PushOutcome::Placed,
            "capture 6 s ahead of a stalled cursor is on time, not ahead of cap"
        );
        assert_eq!(timeline.losses().dropped_ahead_of_cap, 0);
        assert!(matches!(
            timeline.push_outcome_at(
                0,
                wall_cursor + 2 * 48_000,
                frame(0.4, 480),
                backlog(wall_cursor)
            ),
            PushOutcome::AheadOfCap { .. }
        ));
        // Beyond the backlog the old rule holds: the queue stays bounded.
        let far = OUTPUT_BACKLOG_FRAMES + 5 * 48_000;
        assert!(matches!(
            timeline.push_outcome_at(0, far, frame(0.4, 480), backlog(far + 480)),
            PushOutcome::AheadOfCap { .. }
        ));
        // The queued capture plays at its own sample, once the cursor gets there.
        timeline.cursor = wall_cursor - 480;
        let rendered = timeline.render_with_provenance();
        assert!(rendered.captured[..480].iter().all(|captured| *captured));
        assert!(rendered.samples[..960].iter().all(|sample| *sample == 0.4));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn other_platforms_keep_the_one_second_ahead_cap() {
        let mut timeline = AudioTimeline::new();
        let wall_cursor = 6 * 48_000;
        assert!(matches!(
            timeline.push_outcome_at(
                0,
                wall_cursor - 480,
                frame(0.4, 480),
                Backlog {
                    wall_cursor,
                    frames: OUTPUT_BACKLOG_FRAMES,
                }
            ),
            PushOutcome::AheadOfCap { .. }
        ));
        let stop_at = Instant::now();
        let drain = StopDrain::new(stop_at, stop_at - Duration::from_secs(6), PLAYOUT_DELAY);
        assert_eq!(drain.with_backlog(0), drain);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stop_behind_the_wall_clock_drains_the_owed_backlog_within_a_bound() {
        let stop_at = Instant::now();
        let epoch = stop_at - Duration::from_secs(30);
        let drain = StopDrain::new(stop_at, epoch, PLAYOUT_DELAY);
        let base = drain.deadline;
        assert_eq!(drain.target, 30 * 48_000);
        // A cursor 4 s behind may take the bounded drain to hand FFmpeg what
        // it queued: FFmpeg reads it below realtime.
        let owed = drain.with_backlog(26 * 48_000);
        assert_eq!(owed.deadline, base + STOP_BACKLOG_DRAIN_MAX);
        assert!(!owed.done(27 * 48_000, base + Duration::from_secs(6)));
        assert!(owed.done(30 * 48_000, base), "the target still ends it");
        assert!(owed.done(27 * 48_000, base + STOP_BACKLOG_DRAIN_MAX));
        // A cursor that kept pace owes only its playout delay: no extension.
        assert_eq!(drain.with_backlog(drain.target).deadline, base);
        assert_eq!(drain.with_backlog(drain.target - 2_400).deadline, base);
    }

    #[test]
    fn no_input_and_eof_keep_exact_sample_accounting() {
        let mut timeline = AudioTimeline::new();
        assert_eq!(timeline.render_chunk(), vec![0.0; 960]);
        assert!(timeline.push(0, 480, frame(0.5, 480)));
        assert_eq!(timeline.render_chunk(), vec![0.5; 960]);
        for _ in 0..100 {
            assert_eq!(timeline.render_chunk(), vec![0.0; 960]);
        }
        assert_eq!(timeline.cursor(), 102 * 480);
        assert_eq!(timeline.counters().captured_frames, 480);
        assert_eq!(timeline.counters().generated_frames, 101 * 480);
    }

    #[test]
    fn replacement_discards_old_preroll_without_resetting_the_cursor() {
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.2, 960));
        timeline.render_chunk();
        timeline.select_generation(1);
        assert!(!timeline.push(0, 480, frame(0.2, 480)));
        timeline.push(1, 0, frame(0.7, 960));
        assert_eq!(timeline.render_chunk(), vec![0.7; 960]);
        assert_eq!(timeline.cursor(), 960);
        assert_eq!(timeline.counters().discarded_frames, 960);
        assert_eq!(timeline.counters().dropped_frames, 480);
    }

    #[test]
    fn late_overlap_is_trimmed_and_future_buffering_is_bounded() {
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.2, 480));
        timeline.push(0, 240, frame(0.8, 480));
        assert!(!timeline.push(0, MAX_BUFFERED_FRAMES, frame(1.0, 480)));
        assert_eq!(timeline.losses().dropped_ahead_of_cap, 480);
        assert_eq!(timeline.render_chunk(), vec![0.2; 960]);
        let next = timeline.render_chunk();
        assert_eq!(&next[..480], &[0.8; 480]);
        assert_eq!(&next[480..], &[0.0; 480]);
        assert_eq!(timeline.counters().discarded_frames, 240);
    }

    #[test]
    fn buffering_is_sized_in_time_so_small_callbacks_get_the_same_headroom() {
        // 128-frame CoreAudio callbacks (Shure MV7+) arriving 800 ms ahead of a
        // stalled cursor used to hit a 32-packet ceiling after about 85 ms.
        let mut timeline = AudioTimeline::new();
        let packets = 300_u64;
        for index in 0..packets {
            assert!(
                timeline.push(0, index * 128, frame(0.5, 128)),
                "packet {index} was refused"
            );
        }
        assert!(
            timeline.packets.len() <= 10,
            "contiguous packets coalesce: {}",
            timeline.packets.len()
        );
        assert_eq!(timeline.counters().dropped_frames, 0);
        let total = packets * 128;
        let mut fully_captured_chunks = 0;
        while timeline.cursor() < total {
            let chunk = timeline.render_with_provenance();
            if chunk.captured.iter().all(|captured| *captured) {
                fully_captured_chunks += 1;
            }
        }
        assert_eq!(
            fully_captured_chunks,
            (total / CHUNK_FRAMES as u64) as usize
        );
        assert_eq!(timeline.counters().captured_frames, total);
        assert_eq!(timeline.counters().generated_frames, 0);
        assert_eq!(timeline.losses(), BusLosses::default());
        // The ceiling is still a ceiling, in time: one second ahead is refused.
        let cursor = timeline.cursor();
        assert!(!timeline.push(0, cursor + MAX_BUFFERED_FRAMES, frame(0.5, 128)));
        assert_eq!(timeline.losses().dropped_ahead_of_cap, 128);
        assert_eq!(timeline.counters().dropped_frames, 128);
    }

    #[test]
    fn a_frame_is_stale_only_past_the_producer_channel_depth() {
        let now = Instant::now();
        let mut fresh = frame(0.5, 128);
        fresh.captured_at = now - Duration::from_millis(900);
        assert!(valid_fresh_frame(&fresh, now));
        let mut stale = frame(0.5, 128);
        stale.captured_at = now - MAX_FRAME_AGE - Duration::from_millis(1);
        assert!(!valid_fresh_frame(&stale, now));
    }

    #[tokio::test]
    async fn a_bursty_fifo_reader_never_drops_small_microphone_callbacks() {
        use std::io::Read;
        // FFmpeg with a starved demux queue drains the 64 KiB Darwin pipe in
        // gulps. 230 ms of reader silence exceeds the pipe at 48 kHz stereo
        // f32, so the writer blocks for tens of milliseconds each cycle. With
        // 128-frame callbacks that used to overflow the packet ceiling.
        let path =
            crate::audio::native_audio_fifo_path(&format!("bursty-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut buffer = vec![0_u8; 256 * 1024];
            let mut total = 0_usize;
            let started = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(230));
                // Real time on average: after each stall, catch up to the
                // byte budget the wall clock implies, then stall again.
                let budget = started.elapsed().as_secs_f64() * 48_000.0 * 8.0;
                while (total as f64) < budget {
                    match file.read(&mut buffer) {
                        Ok(0) => return total,
                        Ok(count) => total += count,
                        Err(error) => panic!("{error}"),
                    }
                }
            }
        });
        let count = Arc::new(AtomicU64::new(0));
        let producer = paced_test_producer_with_packet(
            "microphone:coreaudio:7",
            0.5,
            count.clone(),
            None,
            128,
        )
        .await;
        let session = attach_prepared(
            Some(InitialAudioSource {
                source: InitialInput::Owned { producer, count },
            }),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let status = session.status();
        session.request_stop();
        drop(session);
        let bytes = reader.join().unwrap();
        assert!(bytes > 0);
        assert_eq!(status.counters.dropped_frames, 0, "{:?}", status.counters);
        // At most 200 ms of the whole take may be anything but captured speech
        // (the playout delay before the first packet lands, plus jitter).
        assert!(
            status.counters.captured_frames + 9_600 >= status.sample_cursor,
            "{:?}",
            status.counters
        );
    }

    #[test]
    fn duplicate_and_fully_late_frames_cannot_confirm_input_health() {
        let epoch = Instant::now();
        let mut frame = frame(0.5, 480);
        frame.captured_at = epoch + Duration::from_millis(10);
        let mut clock = SourceClock::new(&frame, epoch);
        assert_eq!(clock.interval(&frame), Some((0, 480)));
        frame.captured_at += Duration::from_millis(10);
        assert_eq!(clock.interval(&frame), None);
        let mut timeline = AudioTimeline::new();
        timeline.render_chunk();
        assert!(!timeline.push(0, 0, frame));
    }

    #[test]
    fn pressure_discards_old_speech_and_accounts_silent_catchup_without_cursor_jump() {
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.8, 960));
        timeline.render_chunk();
        // A downstream stall advanced wall time, but no corresponding PCM
        // interval has been delivered. Old speech must never be replayed.
        timeline.discard_before(48_000);
        for _ in 0..100 {
            assert!(timeline.render_chunk().iter().all(|value| *value == 0.0));
        }
        assert_eq!(timeline.cursor(), 48_480);
        assert_eq!(timeline.counters().captured_frames, 480);
        assert_eq!(timeline.counters().discarded_frames, 480);
        assert_eq!(timeline.counters().generated_frames, 48_000);
    }

    #[test]
    #[cfg(debug_assertions)]
    fn debug_fixture_late_wakes_preserve_pcm_through_the_real_source_clock_and_timeline() {
        let epoch = Instant::now();
        let mut fixture =
            crate::audio::fixture_clock::FixtureAudioClock::new(epoch + Duration::from_millis(20));
        let mut source_clock = None;
        let mut timeline = AudioTimeline::new();
        for tick in 0..1_000_u64 {
            let now = epoch + Duration::from_millis(tick * 10);
            // Three missed scheduling slots every 200ms, within playout's
            // existing 50ms allowance. No sleeps or hardware are involved.
            if tick % 20 >= 3 || tick < 20 {
                while fixture.deadline() <= now {
                    let timing = fixture.next_packet(now);
                    let mut packet = frame(0.25, 960);
                    packet.timestamp_micros = timing.frame_cursor * 1_000_000 / 48_000;
                    packet.captured_at = timing.captured_at;
                    let clock =
                        source_clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                    let (start, count) = clock.interval(&packet).unwrap();
                    timeline.push(0, start, resample_frame(packet, count));
                }
            }
            if tick >= 6 {
                timeline.render_chunk();
            }
        }
        assert_eq!(timeline.counters().generated_frames, 0);
        assert_eq!(timeline.losses().discarded_overlap, 0);
        assert_eq!(timeline.counters().captured_frames, 994 * 480);
    }

    /// Retest 153: under load a Pulse microphone loses 5 ms every half
    /// second in overruns too short to read as dropouts. Its count falls
    /// 1% behind its capture clock, ten times what the rate estimate may
    /// follow. The mapping steps forward instead of drifting past the playout
    /// delay: nothing lands on audio already played, no silence reaches
    /// 200 ms, and every packet stays within 60 ms of its capture time.
    #[test]
    fn a_count_losing_audio_to_short_overruns_steps_forward_with_its_capture_clock() {
        let epoch = Instant::now();
        let playout = 7_200_u64;
        let mut packet = frame(0.3, 480);
        packet.captured_at = epoch + Duration::from_millis(10);
        let mut clock = SourceClock::new(&packet, epoch);
        let mut timeline = AudioTimeline::new();
        let mut captured_end = 0_u64;
        let (mut silent_run, mut longest_silence, mut heard) = (0_u64, 0_u64, false);
        for index in 0..12_000_u64 {
            captured_end += 480 + if index % 50 == 49 { 240 } else { 0 };
            packet.timestamp_micros = index * 10_000;
            packet.captured_at = epoch + Duration::from_secs_f64(captured_end as f64 / 48_000.0);
            let (start, count) = clock.interval(&packet).unwrap();
            let lag = (captured_end - 480) as i64 - start as i64;
            assert!(
                lag.abs() <= 2_880,
                "packet {index} mapped {lag} frames from its capture"
            );
            timeline.push(0, start, resample_frame(packet.clone(), count));
            while timeline.cursor() + 480 + playout <= captured_end {
                for captured in timeline.render_with_provenance().captured {
                    heard |= captured;
                    silent_run = if captured { 0 } else { silent_run + 1 };
                    if heard {
                        longest_silence = longest_silence.max(silent_run);
                    }
                }
            }
        }
        assert_eq!(timeline.losses().discarded_overlap, 0);
        assert!(
            longest_silence < 9_600,
            "silence of {longest_silence} frames"
        );
    }

    /// Plan 260 L2: a system buffer stamped one slot ahead (ScreenCaptureKit,
    /// ~17 ms) is spliced to the last one, not preceded by silence. The
    /// microphone keeps the gap, and a long step stays a gap on both.
    #[test]
    fn a_system_clock_splices_a_one_buffer_timestamp_step() {
        let epoch = Instant::now();
        let gaps = |splice: f64, step_micros: u64| {
            let mut packet = frame(0.3, 960);
            packet.captured_at = epoch + Duration::from_millis(20);
            let mut clock = SourceClock::new(&packet, epoch).with_splice(splice);
            let (start, count) = clock.interval(&packet).unwrap();
            let mut end = start + count as u64;
            let mut timestamp = 0_u64;
            let mut gaps = Vec::new();
            for index in 1..100_u64 {
                timestamp += 20_000 + if index == 50 { step_micros } else { 0 };
                packet.timestamp_micros = timestamp;
                packet.captured_at = epoch + Duration::from_micros(timestamp + 20_000);
                let (start, count) = clock.interval(&packet).unwrap();
                if start != end {
                    gaps.push(start as i64 - end as i64);
                }
                end = start + count as u64;
            }
            gaps
        };
        assert_eq!(gaps(SYSTEM_SPLICE_FRAMES, 17_110), Vec::<i64>::new());
        let kept = gaps(0.0, 17_110);
        assert!(
            kept.len() == 1 && (820..=823).contains(&kept[0]),
            "the microphone keeps the gap: {kept:?}"
        );
        let long = gaps(SYSTEM_SPLICE_FRAMES, 200_000);
        assert!(
            long.len() == 1 && (9_590..=9_610).contains(&long[0]),
            "a real interruption stays a gap: {long:?}"
        );
    }

    /// The step reads the least lag of a half second, so callbacks that wake
    /// late (a capture time 30 ms past the count, one packet in seven) never
    /// move a mapping that keeps time.
    #[test]
    fn late_callbacks_never_step_a_mapping_that_keeps_time() {
        let epoch = Instant::now();
        let mut packet = frame(0.3, 480);
        packet.captured_at = epoch + Duration::from_millis(10);
        let mut clock = SourceClock::new(&packet, epoch);
        let mut end = 0;
        for index in 0..6_000_u64 {
            packet.timestamp_micros = index * 10_000;
            let late = if index % 7 == 3 { 0.030 } else { 0.0 };
            packet.captured_at = epoch + Duration::from_secs_f64((index + 1) as f64 * 0.01 + late);
            let (start, count) = clock.interval(&packet).unwrap();
            assert!(start.abs_diff(end) <= 1, "packet {index} stepped");
            end = start + count as u64;
        }
    }

    #[test]
    fn device_clock_drift_is_gradually_resampled_with_callback_jitter() {
        for drift in [-100.0, -30.0, 30.0, 100.0] {
            let epoch = Instant::now();
            let mut packet = frame(0.3, 480);
            packet.captured_at = epoch + Duration::from_millis(10);
            let mut clock = SourceClock::new(&packet, epoch);
            let mut end = 0;
            for index in 0..180_000u64 {
                packet.timestamp_micros = index * 10_000;
                let seconds = (index + 1) as f64 * 0.01 * (1.0 + drift / 1_000_000.0);
                let jitter = if index % 2 == 0 { 0.001 } else { -0.001 };
                packet.captured_at = epoch + Duration::from_secs_f64(seconds + jitter);
                let (start, count) = clock.interval(&packet).unwrap();
                assert!(
                    start.abs_diff(end) <= 1,
                    "continuous resampling must not insert clock resets"
                );
                end = start + count as u64;
            }
            let expected = 1800.0 * 48_000.0 * (1.0 + drift / 1_000_000.0);
            assert!(
                (end as f64 - expected).abs() < 48_000.0 * 0.020,
                "drift={drift} error={}ms",
                (end as f64 - expected) / 48.0
            );
        }
    }

    #[test]
    fn partial_stereo_frame_preserves_bytes_and_mute_applies_to_unpublished_frames() {
        struct PartialWriter<'a> {
            bytes: Vec<u8>,
            settings: &'a AudioProcessingSettingsHandle,
        }
        impl Write for PartialWriter<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let count = if self.bytes.is_empty() {
                    3
                } else {
                    bytes.len()
                };
                self.bytes.extend_from_slice(&bytes[..count]);
                self.settings.update(AudioProcessingSettings {
                    noise_suppression: Default::default(),
                    gain_db: 6.0,
                    muted: true,
                });
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 6.0,
            muted: false,
        });
        let mut writer = PartialWriter {
            bytes: vec![],
            settings: &settings,
        };
        let now = Instant::now();
        let result = write_chunk_with_clock(
            &mut writer,
            &[0.25; 960],
            &settings,
            FoldPlan::one_shot(&[0.25; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now,
            || {},
        )
        .unwrap()
        .written;
        let gained = 0.25 * 10.0_f32.powf(6.0 / 20.0);
        assert!((result.samples[0] - gained).abs() < 0.00001);
        assert!((result.samples[1] - gained).abs() < 0.00001);
        assert!(result.samples[2..].iter().all(|sample| *sample == 0.0));
        assert_eq!(result.stale_from, None);
        assert_eq!(
            writer.bytes,
            result
                .samples
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect::<Vec<_>>()
        );
        let frame = AudioFrame {
            timestamp_micros: 20_000,
            captured_within: None,
            captured_at: now,
            sample_rate: 48_000,
            channels: 2,
            samples: result.samples,
        };
        let caption = crate::captions::round_trip_caption_audio_test_frame(&frame);
        assert_eq!(caption.samples, frame.samples);
        assert_eq!(caption.timestamp_micros, 20_000);
    }

    #[test]
    fn stalled_writer_discards_unpublished_speech_and_cancellation_has_a_deadline() {
        struct BlockOnce {
            bytes: Vec<u8>,
            blocked: bool,
        }
        impl Write for BlockOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if !self.blocked {
                    self.blocked = true;
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let now = std::cell::Cell::new(Instant::now());
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let mut writer = BlockOnce {
            bytes: vec![],
            blocked: false,
        };
        let result = write_chunk_with_clock(
            &mut writer,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now.get(),
            || now.set(now.get() + Duration::from_millis(200)),
        )
        .unwrap()
        .written;
        assert!(result.samples.iter().all(|sample| *sample == 0.0));
        assert_eq!(result.stale_from, Some(0));
        let mut writer = BlockOnce {
            bytes: vec![],
            blocked: false,
        };
        let result = write_chunk_with_clock(
            &mut writer,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now.get(),
            || now.set(now.get() + OUTPUT_WRITE_DEADLINE + Duration::from_secs(8)),
        )
        .expect("a computer that slept has refused nothing")
        .written;
        // The slept-through chunk is stale, so it is silence, but the output
        // goes on.
        assert!(result.samples.iter().all(|sample| *sample == 0.0));
        assert_eq!(writer.bytes.len(), 960 * 4);

        /// An FFmpeg that never reads again.
        struct Wedged;
        impl Write for Wedged {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::WouldBlock.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let started = now.get();
        let slept = std::cell::Cell::new(false);
        let result = write_chunk_with_clock(
            &mut Wedged,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now.get(),
            || {
                // One sleep in the middle buys no more than its own length.
                let step = if slept.replace(true) {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(60)
                };
                now.set(now.get() + step);
            },
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::TimedOut);
        let waited = now.get() - started;
        let allowed = Duration::from_secs(60) + OUTPUT_WRITE_DEADLINE;
        assert!(waited <= allowed && waited + Duration::from_millis(400) > allowed);

        // A starved computer that comes round only every 300 ms still gives
        // up: every one of those gaps counts for 250 ms.
        let started = now.get();
        let result = write_chunk_with_clock(
            &mut Wedged,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now.get(),
            || {
                let next = now.get() + Duration::from_millis(300);
                assert!(next - started < OUTPUT_WRITE_DEADLINE * 2, "never gives up");
                now.set(next);
            },
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::TimedOut);
        let stop = AtomicBool::new(false);
        let mut writer = BlockOnce {
            bytes: vec![],
            blocked: false,
        };
        let result = write_chunk_with_clock(
            &mut writer,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &stop,
            &AtomicBool::new(false),
            || now.get(),
            || stop.store(true, Ordering::Release),
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
        assert!(writer.bytes.is_empty());
    }

    /// Ogre, 2026-11-06 (`smoke:multistream-endurance` session B): FFmpeg
    /// frozen for six seconds stopped reading the session audio. The video
    /// writers waited it out; the audio gave up at five seconds and FFmpeg
    /// later died on `apad` silence. The chunk now waits as long as the video
    /// and goes out as stale silence once the reader drains again.
    #[test]
    fn a_six_second_freeze_is_waited_out_as_stale_silence() {
        struct FrozenUntil<'a> {
            bytes: Vec<u8>,
            now: &'a std::cell::Cell<Instant>,
            resume_at: Instant,
        }
        impl Write for FrozenUntil<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.now.get() < self.resume_at {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let started = Instant::now();
        let now = std::cell::Cell::new(started);
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let mut writer = FrozenUntil {
            bytes: vec![],
            now: &now,
            resume_at: started + Duration::from_secs(6),
        };
        let written = write_chunk_with_clock(
            &mut writer,
            &[0.8; 960],
            &settings,
            FoldPlan::one_shot(&[0.8; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now.get(),
            || now.set(now.get() + Duration::from_millis(10)),
        )
        .expect("a six-second freeze is a stall the session waits out")
        .written;
        assert_eq!(writer.bytes.len(), 960 * 4);
        assert!(written.samples.iter().all(|sample| *sample == 0.0));
        assert_eq!(written.stale_from, Some(0));
    }

    /// A chunk keeps its sound as long as the capture queued behind it, and for
    /// 100 ms at least. Then it is silent as ever.
    #[test]
    fn a_waiting_chunk_keeps_its_sound_as_long_as_the_queue_behind_it() {
        struct TakesNothingFor<'a> {
            bytes: Vec<u8>,
            now: &'a std::cell::Cell<Instant>,
            until: Instant,
        }
        impl Write for TakesNothingFor<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                // As in the field: 64 frames went in before the pipe was full.
                let count = match self.bytes.len() {
                    0 => 512,
                    _ if self.now.get() < self.until => {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    _ => bytes.len(),
                };
                self.bytes.extend_from_slice(&bytes[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let started = Instant::now();
        let raw = [0.25; 960];
        let write = |kept_for: Duration, waits: Duration| {
            let now = std::cell::Cell::new(started);
            let mut writer = TakesNothingFor {
                bytes: Vec::new(),
                now: &now,
                until: started + waits,
            };
            let mut scratch = WriterScratch::default();
            let write = write_prepared_chunk_into(
                &mut scratch,
                &mut writer,
                &raw,
                &unmuted(),
                false,
                FoldPlan::one_shot(&raw, 2),
                PeakLimiter::default(),
                kept_for,
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                || now.get(),
                || now.set(now.get() + Duration::from_millis(1)),
            )
            .unwrap();
            assert_eq!(writer.bytes.len(), 960 * 4);
            let sound = scratch.written.iter().filter(|sample| **sample == 0.25);
            (write.written.stale_from, sound.count())
        };
        let ms = Duration::from_millis;
        let cursor = 1_000_000;
        let stall = OutputStall::default();
        let kept = stall.chunk_kept_for(cursor, cursor + CHUNK_FRAMES as u64);
        let queue = MAX_BUFFERED_FRAMES + OUTPUT_BACKLOG_FRAMES;
        assert_eq!(kept, Duration::from_secs(queue / 48_000));
        assert!(kept < OUTPUT_WRITE_DEADLINE);
        assert_eq!(write(kept, ms(300)), (None, 960));
        assert_eq!(write(kept, kept - ms(1)), (None, 960));
        assert_eq!(write(kept, kept + ms(1)), (Some(64), 128));
        // The mix is behind already: only what is left of that time.
        let left = stall.chunk_kept_for(cursor, cursor + CHUNK_FRAMES as u64 + 24_000);
        assert_eq!(left, kept - ms(500));
        // The queue is at its end: 100 ms, so that a reader that is there gets it.
        assert_eq!(stall.chunk_kept_for(cursor, cursor + 2 * queue), ms(100));
        // Together with what waits behind it.
        let wall_cursor = cursor + CHUNK_FRAMES as u64 + queue;
        assert_eq!(stall.stale_floor(wall_cursor), cursor + CHUNK_FRAMES as u64);
    }

    #[test]
    fn silent_drain_overrides_late_unmute_and_preserves_partial_pcm_frame() {
        struct Partial<'a> {
            bytes: Vec<u8>,
            draining: &'a AtomicBool,
            settings: &'a AudioProcessingSettingsHandle,
        }
        impl Write for Partial<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let count = if self.bytes.is_empty() {
                    3
                } else {
                    bytes.len()
                };
                self.bytes.extend_from_slice(&bytes[..count]);
                self.draining.store(true, Ordering::Release);
                self.settings.update(AudioProcessingSettings {
                    noise_suppression: Default::default(),
                    gain_db: 24.0,
                    muted: false,
                });
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let draining = AtomicBool::new(false);
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let mut writer = Partial {
            bytes: Vec::new(),
            draining: &draining,
            settings: &settings,
        };
        let now = Instant::now();
        let written = write_chunk_with_clock(
            &mut writer,
            &[0.25; 960],
            &settings,
            FoldPlan::one_shot(&[0.25; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &draining,
            || now,
            || {},
        )
        .unwrap()
        .written;
        assert_eq!(&written.samples[..2], &[0.25, 0.25]);
        assert!(written.samples[2..].iter().all(|sample| *sample == 0.0));
        assert_eq!(
            written.stale_from, None,
            "intentional stop silence is not stale capture"
        );
        let mut next = Vec::new();
        let written = write_chunk_with_clock(
            &mut next,
            &[0.75; 960],
            &settings,
            FoldPlan::one_shot(&[0.75; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &draining,
            || now,
            || {},
        )
        .unwrap()
        .written;
        assert!(written.samples.iter().all(|sample| *sample == 0.0));
    }

    #[tokio::test]
    async fn silent_drain_cancels_pending_output_observation() {
        let request = source_request("drain-observe", Some("microphone:coreaudio:7"));
        let coordinator = source_coordinator(&request);
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        let mut observe = Some(OutputObservation {
            request,
            coordinator,
            acknowledgement: Some(acknowledgement),
        });
        cancel_drain_observation(&mut observe);
        assert!(observe.is_none());
        assert!(
            receipt
                .await
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("draining")
        );
    }

    #[tokio::test]
    async fn silent_drain_real_bus_retires_capture_freezes_stats_and_cleans_each_exit() {
        use std::io::Read;
        let mut previous: Option<AudioSwitchHandle> = None;
        for exit in [
            "normal-stop",
            "unexpected-reader-exit",
            "forced-reader-exit",
            "pending-switch-drain",
        ] {
            let path = crate::audio::native_audio_fifo_path(&format!(
                "drain-bus-{}",
                uuid::Uuid::new_v4()
            ));
            crate::audio::create_native_audio_fifo(&path).unwrap();
            let reader_path = path.clone();
            let close_reader = Arc::new(AtomicBool::new(false));
            let reader_close = close_reader.clone();
            let (chunks, mut received) = tokio::sync::mpsc::unbounded_channel();
            let (reader_finished, finished) = mpsc::sync_channel(1);
            let reader = thread::spawn(move || {
                let result = (|| -> io::Result<()> {
                    let mut file = std::fs::File::open(reader_path)?;
                    let mut cursor = 0_u64;
                    while !reader_close.load(Ordering::Acquire) {
                        let mut bytes = [0_u8; CHUNK_FRAMES * 8];
                        match file.read_exact(&mut bytes) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                            Err(error) => return Err(error),
                        }
                        let samples: Vec<_> = bytes
                            .chunks_exact(4)
                            .map(|value| f32::from_le_bytes(value.try_into().unwrap()))
                            .collect();
                        cursor += CHUNK_FRAMES as u64;
                        let _ = chunks.send((cursor, samples));
                    }
                    Ok(())
                })();
                let _ = reader_finished.send(result);
            });
            let count = Arc::new(AtomicU64::new(0));
            let producer =
                paced_test_producer("microphone:coreaudio:7", 0.5, count.clone(), None).await;
            let session = attach_prepared(
                Some(InitialAudioSource {
                    source: InitialInput::Owned {
                        producer,
                        count: count.clone(),
                    },
                }),
                path,
                None,
                AudioProcessingSettings::default(),
                Duration::from_secs(1),
            );
            if let Some(old) = previous.take() {
                old.draining.store(true, Ordering::Release);
                old.stop.store(true, Ordering::Release);
            }
            let verified = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let (_, samples) = received
                        .recv()
                        .await
                        .ok_or_else(|| anyhow::anyhow!("Reader ended before captured PCM"))?;
                    if samples.iter().all(|sample| *sample > 0.1) {
                        break;
                    }
                }
                anyhow::ensure!(
                    !session.handle.draining.load(Ordering::Acquire),
                    "retired session affected replacement"
                );
                if exit != "unexpected-reader-exit" {
                    if exit == "pending-switch-drain" {
                        let old_stats = session.stats();
                        let handle = session.switch_handle();
                        session.handle.shared.lock().unwrap().after_ramp =
                            Some(Arc::new(move |_| {
                                handle.request_silent_drain();
                            }));
                        let mut coordinator =
                            crate::live_source_switch::SourceSwitchCoordinator::default();
                        coordinator.start(
                            "test-session".into(),
                            crate::protocol::SourceSelection {
                                cameras: Vec::new(),
                                microphone_id: Some("microphone:coreaudio:7".into()),
                                screen_id: None,
                                window_id: None,
                                camera_id: None,
                                test_pattern: false,
                            },
                        );
                        coordinator.enable_microphone();
                        let coordinator = Arc::new(std::sync::Mutex::new(coordinator));
                        let result = send_test_switch(
                            &session,
                            &coordinator,
                            "pending-drain",
                            Some("microphone:coreaudio:8"),
                            0.8,
                            false,
                            None,
                        )
                        .await
                        .0;
                        anyhow::ensure!(result.is_err(), "prepared source committed after drain");
                        anyhow::ensure!(session.handle.draining.load(Ordering::Acquire));
                        anyhow::ensure!(
                            Arc::ptr_eq(&old_stats, &session.stats()),
                            "drain replaced frozen stats"
                        );
                        anyhow::ensure!(
                            session.status().device_id.as_deref() == Some("microphone:coreaudio:7")
                        );
                        session.handle.shared.lock().unwrap().after_ramp = None;
                    } else {
                        anyhow::ensure!(session.request_silent_drain());
                    }
                    anyhow::ensure!(!session.request_silent_drain(), "drain must be idempotent");
                    let cutoff = session.status().sample_cursor + 2 * CHUNK_FRAMES as u64;
                    let captured = session.stats().captured_frames();
                    let elapsed = session.stats().recording_window_elapsed_secs();
                    session.update_processing_settings(AudioProcessingSettings {
                        noise_suppression: Default::default(),
                        gain_db: 24.0,
                        muted: false,
                    });
                    let mut silent_chunks = 0;
                    while silent_chunks < 5 {
                        let (end, samples) = received
                            .recv()
                            .await
                            .ok_or_else(|| anyhow::anyhow!("Drain closed PCM before owner exit"))?;
                        if end > cutoff {
                            anyhow::ensure!(
                                samples.iter().all(|sample| *sample == 0.0),
                                "Stop released captured speech"
                            );
                            silent_chunks += 1;
                        }
                    }
                    anyhow::ensure!(session.stats().captured_frames() == captured);
                    anyhow::ensure!(session.stats().recording_window_elapsed_secs() == elapsed);
                    if exit == "pending-switch-drain" {
                        let shared = session.handle.shared.lock().unwrap();
                        for id in ["microphone:coreaudio:7", "microphone:coreaudio:8"] {
                            anyhow::ensure!(
                                shared
                                    .retiring
                                    .iter()
                                    .any(|(retired_id, _)| retired_id == id),
                                "Drain discarded the completion receipt for {id}"
                            );
                        }
                    }
                    let retired: Vec<_> = session
                        .handle
                        .shared
                        .lock()
                        .unwrap()
                        .retiring
                        .iter()
                        .map(|(_, state)| state.clone())
                        .collect();
                    anyhow::ensure!(!retired.is_empty(), "Capture was not retired");
                    for mut state in retired {
                        while *state.borrow() == ProducerCompletion::Running {
                            state.changed().await?;
                        }
                        anyhow::ensure!(*state.borrow() == ProducerCompletion::Closed);
                    }
                    anyhow::ensure!(
                        count.load(Ordering::Acquire) == 0,
                        "Capture owner survived drain"
                    );
                }
                Ok::<_, anyhow::Error>(())
            })
            .await;
            session.handle.shared.lock().unwrap().after_ramp = None;
            previous = Some(session.switch_handle());
            let reader_result = if exit != "normal-stop" {
                close_reader.store(true, Ordering::Release);
                Some(finished.recv_timeout(Duration::from_secs(2)))
            } else {
                None
            };
            // Both explicit Stop and unsolicited/forced reader exit retain one
            // final owner. Always clean it before asserting diagnostic failures.
            drop(session);
            let reader_result =
                reader_result.unwrap_or_else(|| finished.recv_timeout(Duration::from_secs(2)));
            if reader_result.is_ok() {
                reader.join().unwrap();
            }
            reader_result.expect("Owned reader did not finish").unwrap();
            verified.expect("Drain readiness/cleanup deadline").unwrap();
            assert_eq!(count.load(Ordering::Acquire), 0);
        }
    }

    #[tokio::test]
    async fn silent_drain_failed_start_drop_retires_source_without_a_reader() {
        let path = crate::audio::native_audio_fifo_path(&format!(
            "drain-unopened-{}",
            uuid::Uuid::new_v4()
        ));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let count = Arc::new(AtomicU64::new(0));
        let producer =
            paced_test_producer("microphone:coreaudio:7", 0.5, count.clone(), None).await;
        let mut closed = producer.completion.as_ref().unwrap().state.clone();
        let session = attach_prepared(
            Some(InitialAudioSource {
                source: InitialInput::Owned {
                    producer,
                    count: count.clone(),
                },
            }),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        drop(session);
        tokio::time::timeout(Duration::from_secs(2), async {
            while *closed.borrow() == ProducerCompletion::Running {
                closed.changed().await.unwrap();
            }
        })
        .await
        .expect("Failed start retained microphone owner");
        assert_eq!(*closed.borrow(), ProducerCompletion::Closed);
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    /// A FIFO with a reader that forwards each chunk's samples until
    /// `close` is set or the writer closes.
    fn handover_pcm_reader(
        tag: &str,
    ) -> (
        PathBuf,
        Arc<AtomicBool>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<f32>>,
        thread::JoinHandle<()>,
    ) {
        use std::io::Read;
        let path = crate::audio::native_audio_fifo_path(&format!(
            "handover-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let reader_path = path.clone();
        let close = Arc::new(AtomicBool::new(false));
        let reader_close = close.clone();
        let (chunks, received) = tokio::sync::mpsc::unbounded_channel();
        let reader = thread::spawn(move || {
            let Ok(mut file) = std::fs::File::open(reader_path) else {
                return;
            };
            while !reader_close.load(Ordering::Acquire) {
                let mut bytes = [0_u8; CHUNK_FRAMES * 8];
                if file.read_exact(&mut bytes).is_err() {
                    break;
                }
                let samples = bytes
                    .chunks_exact(4)
                    .map(|value| f32::from_le_bytes(value.try_into().unwrap()))
                    .collect();
                let _ = chunks.send(samples);
            }
        });
        (path, close, received, reader)
    }

    async fn await_captured_pcm(received: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<f32>>) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let samples = received.recv().await.expect("reader ended before PCM");
                if samples.iter().all(|sample| *sample > 0.1) {
                    return;
                }
            }
        })
        .await
        .expect("captured PCM");
    }

    /// #1068: a Clips session that ends with a hand-over offered parks its
    /// running microphone instead of closing it, on every way a bus ends, and
    /// the next session's bus records from it without reopening anything.
    #[tokio::test]
    async fn a_carried_microphone_outlives_its_bus_and_feeds_the_next_session() {
        const MIC: &str = "microphone:dshow:Test Mic";
        for exit in ["stop", "silent-drain", "reader-exit"] {
            let slot = Arc::new(MicrophoneHandover::default());
            let count = Arc::new(AtomicU64::new(0));
            let producer = paced_test_producer(MIC, 0.5, count.clone(), None).await;
            let mut completion = producer.completion.as_ref().unwrap().state.clone();
            let (path, close_reader, mut received, reader) = handover_pcm_reader("clips");
            let clips = attach_prepared(
                Some(InitialAudioSource {
                    source: InitialInput::Owned {
                        producer,
                        count: count.clone(),
                    },
                }),
                path,
                None,
                AudioProcessingSettings::default(),
                Duration::from_secs(1),
            );
            await_captured_pcm(&mut received).await;
            assert!(
                !clips.offer_microphone_handover(&slot, "microphone:dshow:Other"),
                "{exit}: offered a microphone the next session does not open"
            );
            assert!(clips.offer_microphone_handover(&slot, MIC), "{exit}");
            match exit {
                "stop" => clips.request_stop(),
                "silent-drain" => assert!(clips.request_silent_drain()),
                _ => close_reader.store(true, Ordering::Release),
            }
            let ended = Instant::now();
            drop(clips);
            // The writer does not wait out its 5 s quarantine for a producer
            // it handed on.
            assert!(
                ended.elapsed() < Duration::from_secs(3),
                "{exit}: bus end waited {:?}",
                ended.elapsed()
            );
            close_reader.store(true, Ordering::Release);
            reader.join().unwrap();
            assert_eq!(
                *completion.borrow(),
                ProducerCompletion::Running,
                "{exit}: the carried microphone closed"
            );
            assert_eq!(count.load(Ordering::Acquire), 1, "{exit}");
            assert_eq!(slot.owned_producer_count(), 1, "{exit}");
            assert!(slot.take("microphone:dshow:Other").is_none(), "{exit}");
            let carried = slot.take(MIC).expect("carried microphone");
            assert_eq!(slot.owned_producer_count(), 0, "{exit}");

            let (path, close_reader, mut received, reader) = handover_pcm_reader("record");
            let record = attach_prepared(
                Some(carried),
                path,
                None,
                AudioProcessingSettings::default(),
                Duration::from_secs(1),
            );
            await_captured_pcm(&mut received).await;
            assert_eq!(record.status().device_id.as_deref(), Some(MIC), "{exit}");
            drop(record);
            close_reader.store(true, Ordering::Release);
            reader.join().unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while *completion.borrow() == ProducerCompletion::Running {
                    completion.changed().await.unwrap();
                }
            })
            .await
            .expect("the next session closes the carried microphone");
            assert_eq!(*completion.borrow(), ProducerCompletion::Closed, "{exit}");
            assert_eq!(count.load(Ordering::Acquire), 0, "{exit}");
        }
    }

    /// A plain FFmpeg feeds the real mix: heard, silent for a mute and for what
    /// can still come from it, heard again, never handed to the next session.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_backup_microphone_goes_through_the_mix() {
        use std::os::unix::fs::PermissionsExt;
        let Some(ffmpeg) = crate::ffmpeg::for_tests::real_ffmpeg() else {
            return;
        };
        let program = std::env::temp_dir().join(format!("backup-mic-{}", uuid::Uuid::new_v4()));
        // It stands in for the device: 0.5 on both channels, in real time.
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nexec '{ffmpeg}' -hide_banner -nostdin -loglevel error -re -f lavfi \\\n\
                 -i 'aevalsrc=0.5|0.5:s=48000' -c:a pcm_f32le -f f32le -flush_packets 1 pipe:1\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let id = crate::linux_pulse_audio::linux_pulse_microphone_id("lab_mic");
        let failed = anyhow::anyhow!("the worker failed");
        let source = prepare_initial_backup(
            id.clone(),
            program.to_string_lossy().into_owned(),
            &failed,
            Duration::ZERO,
        )
        .await
        .expect("the backup opens");
        let InitialInput::Owned { count, .. } = &source.source else {
            panic!("the backup is owned");
        };
        let count = count.clone();
        let (path, close_reader, mut received, reader) = handover_pcm_reader("backup");
        let session = attach_prepared(
            Some(source),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        await_captured_pcm(&mut received).await;
        let slot = Arc::new(MicrophoneHandover::default());
        assert!(!session.offer_microphone_handover(&slot, &id));
        let muted = |muted| AudioProcessingSettings {
            muted,
            ..AudioProcessingSettings::default()
        };
        session.update_processing_settings(muted(true));
        tokio::time::sleep(Duration::from_millis(300)).await;
        session.update_processing_settings(muted(false));
        let mut silent = 0;
        let whole = async {
            loop {
                let samples = received.recv().await.expect("the mix runs");
                if samples.iter().all(|sample| *sample == 0.0) {
                    silent += 1;
                } else if silent > 0 && samples.iter().all(|sample| *sample > 0.4) {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), whole)
            .await
            .expect("heard again after the mute");
        // 300 ms, the release of 40 ms, and 250 ms on the way: 590 ms.
        assert!((56..150).contains(&silent), "{silent} silent chunks");
        drop(session);
        close_reader.store(true, Ordering::Release);
        reader.join().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while count.load(Ordering::Acquire) != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the backup closes with its session");
        std::fs::remove_file(&program).unwrap();
    }

    #[tokio::test]
    async fn the_backup_never_starts_while_the_worker_is_still_there() {
        let id = crate::linux_pulse_audio::linux_pulse_microphone_id("lab_mic");
        let failed = anyhow::Error::from(PreparationCleanupPending("It failed.".into()))
            .context("Microphone opening failed");
        let refused = prepare_initial_backup(id, "/no/ffmpeg".into(), &failed, Duration::ZERO)
            .await
            .expect_err("refused");
        assert!(refused.to_string().contains("still holds"), "{refused:#}");
    }

    #[test]
    fn the_backup_gets_only_the_start_time_that_is_left() {
        let windows = "microphone:windows-dshow:00";
        let linux = "microphone:linux-pulse:00";
        let seconds = Duration::from_secs;
        assert_eq!(microphone_readiness_budget(windows), seconds(10));
        assert_eq!(
            backup_readiness_budget(windows, seconds(1)),
            Some(seconds(11))
        );
        assert_eq!(backup_readiness_budget(linux, seconds(1)), Some(seconds(3)));
        // The worker took 8 s for its check and 10 s to say nothing.
        assert_eq!(
            backup_readiness_budget(windows, seconds(18)),
            Some(seconds(4))
        );
        assert_eq!(backup_readiness_budget(windows, seconds(20)), None);
        assert_eq!(backup_readiness_budget(windows, seconds(60)), None);
    }

    /// A window that closed before the bus ended (the new session failed or
    /// gave up waiting) gets nothing: the bus closes its microphone as it
    /// always did, and nothing is left open.
    #[tokio::test]
    async fn a_closed_handover_window_closes_the_microphone_with_its_bus() {
        const MIC: &str = "microphone:dshow:Test Mic";
        let slot = Arc::new(MicrophoneHandover::default());
        let count = Arc::new(AtomicU64::new(0));
        let producer = paced_test_producer(MIC, 0.5, count.clone(), None).await;
        let mut completion = producer.completion.as_ref().unwrap().state.clone();
        let (path, close_reader, mut received, reader) = handover_pcm_reader("closed");
        let clips = attach_prepared(
            Some(InitialAudioSource {
                source: InitialInput::Owned {
                    producer,
                    count: count.clone(),
                },
            }),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        await_captured_pcm(&mut received).await;
        assert!(clips.offer_microphone_handover(&slot, MIC));
        assert!(!slot.close(), "nothing carried yet");
        drop(clips);
        close_reader.store(true, Ordering::Release);
        reader.join().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while *completion.borrow() == ProducerCompletion::Running {
                completion.changed().await.unwrap();
            }
        })
        .await
        .expect("the microphone closes with its bus");
        assert_eq!(*completion.borrow(), ProducerCompletion::Closed);
        assert_eq!(count.load(Ordering::Acquire), 0);
        assert_eq!(slot.owned_producer_count(), 0);
        assert!(slot.take(MIC).is_none());
    }

    /// A carried microphone the new session never took (it opened another
    /// device, or failed before the microphone) closes with the window.
    #[tokio::test]
    async fn an_unclaimed_carried_microphone_closes_with_the_window() {
        const MIC: &str = "microphone:dshow:Test Mic";
        let slot = Arc::new(MicrophoneHandover::default());
        let count = Arc::new(AtomicU64::new(0));
        let producer = paced_test_producer(MIC, 0.5, count.clone(), None).await;
        let mut completion = producer.completion.as_ref().unwrap().state.clone();
        let (path, close_reader, mut received, reader) = handover_pcm_reader("unclaimed");
        let clips = attach_prepared(
            Some(InitialAudioSource {
                source: InitialInput::Owned {
                    producer,
                    count: count.clone(),
                },
            }),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        await_captured_pcm(&mut received).await;
        assert!(clips.offer_microphone_handover(&slot, MIC));
        drop(clips);
        close_reader.store(true, Ordering::Release);
        reader.join().unwrap();
        assert_eq!(slot.owned_producer_count(), 1);
        assert_eq!(*completion.borrow(), ProducerCompletion::Running);
        assert!(slot.close(), "the window dropped the carried microphone");
        tokio::time::timeout(Duration::from_secs(2), async {
            while *completion.borrow() == ProducerCompletion::Running {
                completion.changed().await.unwrap();
            }
        })
        .await
        .expect("the unclaimed microphone closes");
        assert_eq!(*completion.borrow(), ProducerCompletion::Closed);
        assert_eq!(count.load(Ordering::Acquire), 0);
        assert_eq!(slot.owned_producer_count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn absent_input_keeps_one_pipe_open_with_truthful_silence_through_stop() {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let path =
            std::env::temp_dir().join(format!("videorc-silent-bus-{}.fifo", uuid::Uuid::new_v4()));
        crate::fifo::create(&path).unwrap();
        // macOS can leave a blocking FIFO read parked after every writer
        // closes. Open nonblocking before attach, and explicitly signal when
        // SessionAudio Drop has finished instead of relying on EOF wakeup.
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        let writer_stopped = Arc::new(AtomicBool::new(false));
        let reader_stop = writer_stopped.clone();
        let (reader_finished, finished) = mpsc::sync_channel(1);
        let reader = thread::spawn(move || {
            let result = (|| -> io::Result<Vec<u8>> {
                let mut bytes = vec![];
                let mut buffer = [0_u8; 16_384];
                loop {
                    // Read the flag before the read: an empty read that
                    // follows a stop the writer had already signalled means
                    // every byte it wrote has been drained.
                    let stopped = reader_stop.load(Ordering::Acquire);
                    match file.read(&mut buffer) {
                        Ok(0) => {
                            if stopped {
                                return Ok(bytes);
                            }
                        }
                        Ok(count) => {
                            bytes.extend_from_slice(&buffer[..count]);
                            continue;
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            if stopped {
                                return Ok(bytes);
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(error),
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            })();
            let _ = reader_finished.send(result);
        });
        let session = attach(
            None,
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while session.status().sample_cursor < 960 && Instant::now() < deadline {
            thread::yield_now();
        }
        let status = session.status();
        let input_before_stop = session.input_state();
        session.request_stop();
        let input_after_stop = session.input_state();
        let selected_after_stop = session.has_selected_input();
        let loss_after_stop = session.claim_source_loss_event();
        drop(session);
        writer_stopped.store(true, Ordering::Release);
        let bytes = finished
            .recv_timeout(Duration::from_secs(2))
            .expect("owned FIFO reader finishes after writer stop")
            .expect("FIFO read succeeds");
        reader.join().unwrap();
        // Assert only after both owners have closed, including failure paths.
        assert!(status.sample_cursor >= 960);
        assert_eq!(input_before_stop, NativeAudioInputState::Silent);
        assert!(!status.selected_input);
        assert_eq!(status.counters.captured_frames, 0);
        assert_eq!(status.counters.generated_frames, status.sample_cursor);
        assert_eq!(input_after_stop, NativeAudioInputState::Stopped);
        assert!(!selected_after_stop);
        assert_eq!(loss_after_stop, None);
        assert!(bytes.len() >= 960 * 8);
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn pressure_accounting_intersects_real_samples_with_only_the_replaced_suffix() {
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.5, 240));
        let chunk = timeline.render_with_provenance();
        timeline.account_stale_chunk(&chunk, Some(240));
        assert_eq!(timeline.counters().captured_frames, 240);
        assert_eq!(timeline.counters().generated_frames, 240);
        assert_eq!(timeline.counters().discarded_frames, 0);
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 240, frame(0.5, 240));
        let chunk = timeline.render_with_provenance();
        timeline.account_stale_chunk(&chunk, Some(300));
        assert_eq!(timeline.counters().captured_frames, 60);
        assert_eq!(timeline.counters().generated_frames, 420);
        assert_eq!(timeline.counters().discarded_frames, 180);
    }

    #[test]
    fn silent_pcm_is_real_capture_and_malformed_formats_are_not() {
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.0, 480));
        timeline.render_chunk();
        assert_eq!(timeline.counters().captured_frames, 480);
        assert_eq!(timeline.counters().generated_frames, 0);
        let mut malformed = frame(0.4, 480);
        malformed.sample_rate = 44100;
        assert!(!timeline.push(0, 480, malformed));
        assert!(!timeline.push(0, 480, frame(f32::NAN, 480)));
    }
    fn source_request(
        id: &str,
        device_id: Option<&str>,
    ) -> crate::live_source_switch::SourceSwitchParams {
        crate::live_source_switch::SourceSwitchParams {
            session_id: "test-session".into(),
            request_id: id.into(),
            expected_source_revision: 0,
            kind: crate::live_source_switch::SourceKind::Microphone,
            device_id: device_id.map(str::to_string),
            protected_overlay_window_ids: vec![],
            camera: None,
        }
    }

    fn source_coordinator(
        request: &crate::live_source_switch::SourceSwitchParams,
    ) -> Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>> {
        let mut coordinator = crate::live_source_switch::SourceSwitchCoordinator::default();
        coordinator.start(
            request.session_id.clone(),
            crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        coordinator.enable_microphone();
        coordinator.admit(request).unwrap();
        Arc::new(std::sync::Mutex::new(coordinator))
    }

    /// The controls of a microphone that never was muted.
    pub(super) fn unmuted() -> AudioProcessingSettingsHandle {
        AudioProcessingSettingsHandle::new(AudioProcessingSettings::default())
    }

    /// The microphone switched to has its queue filled before it is heard: a mute
    /// covers that sound too.
    #[test]
    fn a_mute_covers_the_microphone_that_is_switched_to() {
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings {
            muted: true,
            ..AudioProcessingSettings::default()
        });
        // The switch is 10 ms after the epoch, and the sound 10 ms after that.
        let end = Instant::now();
        let epoch = end - Duration::from_millis(30);
        settings.update(AudioProcessingSettings::default());
        for (settings, heard) in [(settings, 0.0), (unmuted(), 0.7)] {
            let (mut handoff, sender) = handoff(epoch, 0, epoch);
            let mut packet = frame(0.7, 480);
            packet.captured_at = end;
            sender.send(packet).unwrap();
            handoff.poll(epoch, || end, &settings);
            let queued: Vec<f32> = handoff
                .pcm
                .packets
                .iter()
                .flat_map(|packet| packet.samples.iter().copied())
                .collect();
            assert_eq!(queued.len(), 960);
            assert!(queued.iter().all(|sample| *sample == heard), "{heard}");
        }
    }

    /// The new microphone keeps sending while the bus takes its buffers in.
    /// One captured after the bus began to is kept: thrown away, it was a hole
    /// in the recording soon after the change.
    #[test]
    fn sound_that_comes_in_while_a_handoff_drains_is_kept() {
        let epoch = Instant::now();
        let (mut handoff, sender) = handoff(epoch, 0, epoch);
        assert_eq!(handoff.cutover, 480);
        for packet in 1..=3_u64 {
            let mut sound = frame(0.7, 480);
            sound.timestamp_micros = packet * 10_000;
            sound.captured_at = epoch + CHUNK_DURATION * (packet as u32 + 1);
            sender.send(sound).unwrap();
        }
        // Each look at the clock is a buffer later, as on a computer that
        // pauses this thread.
        let clock = std::cell::Cell::new(epoch + CHUNK_DURATION);
        let now = || {
            clock.set(clock.get() + CHUNK_DURATION);
            clock.get()
        };
        handoff.poll(epoch, now, &unmuted());
        assert_eq!(handoff.pcm.counters.discarded_frames, 0);
        assert!(handoff.pcm.covers(480, 3 * 480), "no hole in the new sound");
    }

    fn handoff(
        epoch: Instant,
        cursor: u64,
        now: Instant,
    ) -> (PendingHandoff, mpsc::Sender<AudioFrame>) {
        let (sender, receiver) = mpsc::channel();
        let (completion_guard, completion) = completion_channel();
        drop(completion_guard);
        let candidate = ManagedProducer {
            device_id: "microphone:coreaudio:7".into(),
            device_name: "Target".into(),
            receiver: Some(receiver),
            stats: Arc::new(AudioCaptureStats::default()),
            stop: None,
            completion: Some(completion),
            stop_cause: None,
            #[cfg(debug_assertions)]
            caption_injector: None,
        };
        let request = source_request("switch", Some("microphone:coreaudio:7"));
        let coordinator = source_coordinator(&request);
        let cancelled = coordinator.lock().unwrap().cancellation(&request).unwrap();
        let (acknowledgement, _) = tokio::sync::oneshot::channel();
        let command = AudioSwitchCommand {
            purpose: HandoffPurpose::Commit,
            request,
            coordinator,
            cancelled,
            candidate: Some(candidate),
            admitted_at: now,
            acknowledgement,
        };
        (PendingHandoff::new(command, 1, cursor, epoch, now), sender)
    }

    /// Changing the microphone during a take: a new one that reports a long
    /// latency must cover the cutover, or the change is refused.
    #[test]
    fn a_change_to_a_microphone_with_a_long_latency_is_taken() {
        let change = |reported_ms: u64, denoise: bool, with_room: bool| {
            let epoch = Instant::now();
            let asked_at = epoch + Duration::from_secs(1);
            // The chunk the bus writes at `now`, once its pass is due.
            let cursor_at = |now| {
                (wall_cursor_at(now, epoch, SYSTEM_AUDIO_PLAYOUT_DELAY) + 1) / 480 * 480 - 480
            };
            let (handoff, sender) = handoff(epoch, cursor_at(asked_at), asked_at);
            let mut handoff = handoff.with_delay(0, SYSTEM_AUDIO_PLAYOUT_DELAY);
            if with_room {
                handoff =
                    handoff.with_room(MicrophoneRoom::new(SYSTEM_AUDIO_PLAYOUT_DELAY, 0, denoise));
            }
            let stats = handoff.command.candidate.as_ref().unwrap().stats.clone();
            stats.record_hand_over_age(Duration::from_millis(reported_ms + 10));
            for pass in 0..200_u32 {
                let now = asked_at + CHUNK_DURATION * pass;
                let mut packet = frame(0.25, 480);
                packet.timestamp_micros = u64::from(pass) * 10_000;
                // The buffer came 9 ms before the pass that picks it up.
                packet.captured_at = now - Duration::from_millis(9 + reported_ms);
                sender.send(packet).unwrap();
                handoff.poll(epoch, || now, &unmuted());
                match handoff.action(cursor_at(now), now, false) {
                    HandoffAction::Continue => {}
                    HandoffAction::RampOld => handoff.old_ramped_down = true,
                    action => return action,
                }
            }
            HandoffAction::Continue
        };
        for denoise in [false, true] {
            for reported in [5, 80, 115, 124, 125, 126, 135, 150, 200, 250] {
                assert_eq!(
                    change(reported, denoise, true),
                    HandoffAction::Commit,
                    "{reported} ms reported, denoise {denoise}"
                );
            }
        }
        assert_eq!(change(200, false, false), HandoffAction::Cancel);
    }

    #[test]
    fn handoff_requires_complete_boundary_coverage_and_an_old_source_ramp() {
        let epoch = Instant::now();
        let now = epoch + Duration::from_millis(20);
        let (mut handoff, _sender) = handoff(epoch, 480, now);
        assert_eq!(handoff.cutover, 960);
        handoff.pcm.push(1, 960, frame(0.8, 1));
        assert!(!handoff.ready(), "one sample is not a healthy next chunk");
        assert_eq!(handoff.action(480, now, false), HandoffAction::Continue);
        assert_eq!(
            handoff.cutover, 1440,
            "late preparation must defer the ramp and boundary together"
        );
        handoff.pcm.push(1, 1440, frame(0.8, 480));
        assert_eq!(handoff.action(960, now, false), HandoffAction::RampOld);
        assert_eq!(
            handoff.action(1440, now, false),
            HandoffAction::Cancel,
            "no commit without an acknowledged old envelope"
        );
        handoff.old_ramped_down = true;
        assert_eq!(handoff.action(1440, now, false), HandoffAction::Commit);
        handoff.command.cancelled.store(true, Ordering::Release);
        assert_eq!(handoff.action(1440, now, false), HandoffAction::Cancel);
        assert!(
            handoff.old_ramped_down,
            "cancellation must restore the old envelope"
        );
    }

    #[test]
    fn handoff_variable_blocks_trim_preparation_and_reject_discontinuous_coverage() {
        let epoch = Instant::now();
        let now = epoch + Duration::from_millis(20);
        let (mut handoff, sender) = handoff(epoch, 480, now);
        let mut first = frame(-0.8, 300);
        first.timestamp_micros = 15_000;
        first.captured_at = epoch + Duration::from_nanos(1_020 * 1_000_000_000 / 48_000);
        sender.send(first).unwrap();
        let mut second = frame(0.7, 500);
        second.timestamp_micros = 21_250;
        second.captured_at = epoch + Duration::from_nanos(1_520 * 1_000_000_000 / 48_000);
        sender.send(second).unwrap();
        handoff.poll(epoch, || epoch + Duration::from_millis(35), &unmuted());
        assert!(handoff.ready());
        assert_eq!(handoff.pcm.counters.discarded_frames, 240);
        assert!(handoff.pcm.packets.iter().all(|packet| packet.start >= 960));
        let committed = AudioCaptureStats::default();
        let totals = AudioCaptureStats::default();
        handoff
            .pcm
            .record_buffered_capture_evidence(&committed, &totals);
        assert_eq!(committed.received_capture_frames(), 560);
        assert_eq!(committed.capture_session_peak(), 0.8);
        assert_eq!(totals.received_capture_frames(), 560);
        assert_eq!(totals.capture_session_peak(), 0.8);
        let chunk = handoff.pcm.render_chunk();
        assert_eq!(&chunk[..120], &vec![-0.8; 120]);
        assert_eq!(&chunk[120..], &vec![0.7; 840]);
        let mut timeline = AudioTimeline::new();
        timeline.push(0, 0, frame(0.1, 200));
        timeline.push(0, 201, frame(0.2, 279));
        assert!(
            !timeline.covers(0, 480),
            "a missing sample must not confirm full coverage"
        );
        assert_eq!(
            next_cutover_sample(0, Duration::from_nanos(10_000_001)),
            960
        );
        assert_eq!(
            next_cutover_sample(0, Duration::from_nanos(10_020_834)),
            960
        );
    }

    #[test]
    fn eof_after_candidate_readiness_and_stop_both_preserve_old_route() {
        let epoch = Instant::now();
        let (mut handoff, sender) = handoff(epoch, 0, epoch);
        handoff.pcm.push(1, 480, frame(0.7, 480));
        drop(sender);
        handoff.poll(epoch, || epoch, &unmuted());
        assert_eq!(handoff.action(0, epoch, false), HandoffAction::Cancel);
        assert_eq!(handoff.action(0, epoch, true), HandoffAction::Cancel);
        assert_eq!(
            handoff
                .command
                .coordinator
                .lock()
                .unwrap()
                .snapshot("test-session")
                .unwrap()
                .confirmed
                .microphone_id,
            None
        );
    }

    struct SignalDrop(mpsc::Sender<()>);
    impl Drop for SignalDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    fn fake_source(
        receiver: mpsc::Receiver<AudioFrame>,
        closed: mpsc::Sender<()>,
    ) -> ProducerSource {
        ProducerSource {
            device_id: "test:microphone".into(),
            device_name: "Test microphone".into(),
            receiver,
            stats: Arc::new(AudioCaptureStats::default()),
            _owner: Box::new(SignalDrop(closed)),
            failure: None,
            stderr_tail: None,
            stop_cause: None,
            #[cfg(debug_assertions)]
            caption_injector: None,
        }
    }

    #[tokio::test]
    async fn cancelled_open_and_ready_handoffs_close_the_owned_source_before_releasing_capacity() {
        for boundary in [OwnerPhase::BeforeOpened, OwnerPhase::BeforeReady] {
            let count = Arc::new(AtomicU64::new(0));
            let (pcm, receiver) = mpsc::channel();
            let (closed_tx, closed_rx) = mpsc::channel();
            let (boundary_tx, boundary_rx) = tokio::sync::oneshot::channel();
            let boundary_tx = std::sync::Mutex::new(Some(boundary_tx));
            let (release_tx, release_rx) = mpsc::channel();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            let worker_count = count.clone();
            let task = tokio::spawn(async move {
                prepare_producer_with(
                    move || {
                        pcm.send(frame(0.0, 480)).unwrap();
                        Ok(fake_source(receiver, closed_tx))
                    },
                    Arc::new(AtomicBool::new(false)),
                    worker_count,
                    move |task| {
                        thread::Builder::new().spawn(move || {
                            task();
                            let _ = done_tx.send(());
                        })
                    },
                    move |phase| {
                        if phase == boundary {
                            let _ = boundary_tx.lock().unwrap().take().unwrap().send(());
                            release_rx.recv().unwrap();
                        }
                    },
                    true,
                )
                .await
            });
            tokio::time::timeout(Duration::from_secs(2), boundary_rx)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(count.load(Ordering::Acquire), 1);
            task.abort();
            assert!(matches!(task.await,Err(error) if error.is_cancelled()));
            release_tx.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), done_rx)
                .await
                .unwrap()
                .unwrap();
            closed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(count.load(Ordering::Acquire), 0);
        }
    }

    #[tokio::test]
    async fn failed_owner_spawn_returns_capacity_and_never_opens_a_device() {
        let count = Arc::new(AtomicU64::new(0));
        let opened = Arc::new(AtomicBool::new(false));
        let worker_opened = opened.clone();
        let result = prepare_producer_with(
            move || {
                worker_opened.store(true, Ordering::Release);
                unreachable!()
            },
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            |_task| Err(io::Error::other("injected spawn failure")),
            |_| {},
            true,
        )
        .await;
        assert!(result.is_err());
        assert!(!opened.load(Ordering::Acquire));
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn owner_capacity_stays_bounded_until_actual_driver_close() {
        let count = Arc::new(AtomicU64::new(0));
        let first = ProducerPermit::acquire(count.clone()).unwrap();
        let second = ProducerPermit::acquire(count.clone()).unwrap();
        assert!(ProducerPermit::acquire(count.clone()).is_err());
        drop(first);
        let replacement = ProducerPermit::acquire(count.clone()).unwrap();
        assert_eq!(count.load(Ordering::Acquire), 2);
        drop(second);
        drop(replacement);
        assert_eq!(count.load(Ordering::Acquire), 0);
    }
    struct PcmTestOwner {
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Drop for PcmTestOwner {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }
    async fn paced_test_producer(
        id: &str,
        value: f32,
        count: Arc<AtomicU64>,
        controls: Option<(AudioProcessingSettingsHandle, AudioProcessingSettings)>,
    ) -> ManagedProducer {
        paced_test_producer_with_packet(id, value, count, controls, 480).await
    }

    async fn paced_test_producer_with_packet(
        id: &str,
        value: f32,
        count: Arc<AtomicU64>,
        controls: Option<(AudioProcessingSettingsHandle, AudioProcessingSettings)>,
        packet_frames: usize,
    ) -> ManagedProducer {
        try_paced_test_producer(id, value, count, controls, packet_frames)
            .await
            .unwrap()
    }

    async fn try_paced_test_producer(
        id: &str,
        value: f32,
        count: Arc<AtomicU64>,
        controls: Option<(AudioProcessingSettingsHandle, AudioProcessingSettings)>,
        packet_frames: usize,
    ) -> anyhow::Result<ManagedProducer> {
        let id = id.to_string();
        prepare_producer_with(
            move || {
                let (sender, receiver) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let producer_stop = stop.clone();
                let epoch = Instant::now();
                let worker = thread::spawn(move || {
                    let packet_nanos =
                        packet_frames as u64 * 1_000_000_000 / u64::from(NATIVE_AUDIO_SAMPLE_RATE);
                    for index in 0_u64.. {
                        let end = epoch + Duration::from_nanos((index + 1) * packet_nanos);
                        // Media pacing only; readiness and cleanup use channels.
                        if let Some(remaining) = end.checked_duration_since(Instant::now()) {
                            thread::sleep(remaining);
                        }
                        if producer_stop.load(Ordering::Acquire) {
                            break;
                        }
                        let mut packet = frame(value, packet_frames);
                        packet.timestamp_micros = index * packet_frames as u64 * 1_000_000
                            / u64::from(NATIVE_AUDIO_SAMPLE_RATE);
                        packet.captured_at = end;
                        if sender.send(packet).is_err() {
                            break;
                        }
                    }
                });
                Ok(ProducerSource {
                    device_id: id.clone(),
                    device_name: id,
                    receiver,
                    stats: Arc::new(AudioCaptureStats::default()),
                    failure: None,
                    stderr_tail: None,
                    stop_cause: None,
                    _owner: Box::new(PcmTestOwner {
                        stop,
                        thread: Some(worker),
                    }),
                    #[cfg(debug_assertions)]
                    caption_injector: None,
                })
            },
            Arc::new(AtomicBool::new(false)),
            count,
            spawn_owner,
            move |phase| {
                if phase == OwnerPhase::BeforeReady
                    && let Some((handle, settings)) = controls.as_ref()
                {
                    handle.update(*settings);
                }
            },
            true,
        )
        .await
    }

    async fn send_test_switch(
        session: &SessionAudio,
        coordinator: &Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        id: &str,
        target: Option<&str>,
        value: f32,
        cancel_after_ramp: bool,
        controls: Option<AudioProcessingSettings>,
    ) -> (anyhow::Result<AudioCommitReceipt>, Option<u64>) {
        let mut request = source_request(id, target);
        request.expected_source_revision = coordinator
            .lock()
            .unwrap()
            .snapshot("test-session")
            .unwrap()
            .source_revision;
        let cancelled = {
            let mut coordinator = coordinator.lock().unwrap();
            coordinator.admit(&request).unwrap();
            coordinator.cancellation(&request).unwrap()
        };
        // Open as a real switch does: the microphone the previous switch
        // retired may still hold its pool slot while its owner closes.
        let controls = controls.map(|settings| (session.processing_settings.clone(), settings));
        let count = session.handle.producer_count.clone();
        let candidate = match target {
            Some(id) => Some(
                session
                    .handle
                    .open_after_retired_close(
                        &request,
                        coordinator,
                        &cancelled,
                        &mut |id: String| {
                            let count = count.clone();
                            let controls = controls.clone();
                            async move {
                                try_paced_test_producer(&id, value, count, controls, 480).await
                            }
                        },
                        id.to_string(),
                    )
                    .await
                    .unwrap(),
            ),
            None => None,
        };
        let (ramp_tx, ramp_rx) = mpsc::channel();
        if cancel_after_ramp {
            let cancellation = cancelled.clone();
            session.handle.shared.lock().unwrap().after_ramp = Some(Arc::new(move |start| {
                cancellation.store(true, Ordering::Release);
                ramp_tx.send(start + 480).unwrap();
            }));
        }
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        session
            .handle
            .commands
            .try_send(AudioSwitchCommand {
                purpose: HandoffPurpose::Commit,
                request: request.clone(),
                coordinator: coordinator.clone(),
                cancelled,
                candidate,
                admitted_at: Instant::now(),
                acknowledgement,
            })
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap();
        let cancelled_at = if cancel_after_ramp {
            session.handle.shared.lock().unwrap().after_ramp = None;
            Some(ramp_rx.recv_timeout(Duration::from_secs(1)).unwrap())
        } else {
            None
        };
        if let Err(error) = &result {
            coordinator
                .lock()
                .unwrap()
                .finish(
                    &request,
                    crate::live_source_switch::SwitchStage::Failed,
                    Some(error.to_string()),
                )
                .unwrap();
        }
        (result, cancelled_at)
    }

    #[tokio::test]
    async fn real_bus_handoffs_preserve_one_pcm_stream_ramps_mute_none_and_cancelled_old_route() {
        use std::io::Read;
        let path =
            crate::audio::native_audio_fifo_path(&format!("switch-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let reader_path = path.clone();
        let (progress_tx, progress_rx) = tokio::sync::mpsc::unbounded_channel();
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut chunk = [0u8; 3840];
                match file.read_exact(&mut chunk) {
                    Ok(()) => {
                        bytes.extend_from_slice(&chunk);
                        let decoded = chunk
                            .chunks_exact(8)
                            .map(|frame| f32::from_le_bytes(frame[..4].try_into().unwrap()))
                            .collect::<Vec<_>>();
                        let _ = progress_tx.send((bytes.len() / 8, decoded));
                    }
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                    Err(error) => panic!("{error}"),
                }
            }
            bytes
        });
        let session = attach(
            None,
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_secs(1),
        );
        let mut progress_rx = progress_rx;
        tokio::time::timeout(Duration::from_secs(2), progress_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let mut initial = crate::live_source_switch::SourceSwitchCoordinator::default();
        initial.start(
            "test-session".into(),
            crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        initial.enable_microphone();
        let coordinator = Arc::new(std::sync::Mutex::new(initial));
        assert!(!session.caption_start_eligible());
        let a = send_test_switch(
            &session,
            &coordinator,
            "a",
            Some("microphone:coreaudio:7"),
            0.4,
            false,
            None,
        )
        .await
        .0
        .unwrap();
        assert!(session.caption_start_eligible());
        let b = send_test_switch(
            &session,
            &coordinator,
            "b",
            Some("microphone:coreaudio:8"),
            0.8,
            false,
            Some(AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: -3.0,
                muted: true,
            }),
        )
        .await
        .0
        .unwrap();
        session.update_processing_settings(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: -3.0,
            muted: false,
        });
        // Acknowledgement delivery and Tokio scheduling are not a PCM boundary.
        // Wait for an actual complete decoded chunk with the new controls before
        // replacing B, and retain its exact sample interval for the assertion.
        let expected_b = 0.8 * 10.0_f32.powf(-3.0 / 20.0);
        let unmuted_b = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let (end, decoded) = progress_rx.recv().await.unwrap();
                if end >= b.cutover_sample as usize + 960
                    && decoded.iter().all(|sample| sample.abs() > 0.001)
                {
                    break end - decoded.len()..end;
                }
            }
        })
        .await
        .expect("B never emitted a full chunk with the confirmed controls");
        let none = send_test_switch(&session, &coordinator, "none", None, 0.0, false, None)
            .await
            .0
            .unwrap();
        assert!(!session.caption_start_eligible());
        session.update_processing_settings(AudioProcessingSettings::default());
        let a2 = send_test_switch(
            &session,
            &coordinator,
            "a2",
            Some("microphone:coreaudio:7"),
            0.4,
            false,
            None,
        )
        .await
        .0
        .unwrap();
        // Only this exact-envelope subcase controls producer input availability.
        // Ordinary A/B/None above uses the paced native producer unchanged. An
        // OS-thread scheduling gap is valid silence, but is not an envelope oracle.
        session.handle.shared.lock().unwrap().cancellation_input = Some((
            a2.generation,
            |timeline| {
                eprintln!(
                    "cancellation input boundary={} queued={} captured={} generated={} discarded={}",
                    timeline.cursor(),
                    timeline.packets.len(),
                    timeline.counters.captured_frames,
                    timeline.counters.generated_frames,
                    timeline.counters.discarded_frames
                );
                timeline.packets.clear();
                timeline.packets.push_back(QueuedPcm {
                    start: timeline.cursor(),
                    samples: vec![0.4; CHUNK_FRAMES * 2],
                });
            },
        ));
        let (cancelled, boundary) = send_test_switch(
            &session,
            &coordinator,
            "cancelled-b",
            Some("microphone:coreaudio:8"),
            0.8,
            true,
            None,
        )
        .await;
        assert!(cancelled.is_err());
        let boundary = boundary.unwrap();
        loop {
            let (frames, _) = tokio::time::timeout(Duration::from_secs(2), progress_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if frames >= boundary as usize + 480 {
                break;
            }
        }
        session.handle.shared.lock().unwrap().cancellation_input = None;
        assert_eq!(
            session.status().device_id.as_deref(),
            Some("microphone:coreaudio:7")
        );
        let final_none =
            send_test_switch(&session, &coordinator, "final-none", None, 0.0, false, None)
                .await
                .0
                .unwrap();
        session.request_stop();
        let observation = session.observation(true);
        assert!(
            observation.selected_input,
            "final totals retain earlier selected microphone evidence"
        );
        assert!(observation.captured_frames >= 960);
        assert!(observation.session_peak >= 0.39);
        assert!(observation.capture_session_peak >= 0.39);
        assert!(observation.received_capture_frames > 0);
        let removed = session.observation(false);
        assert_eq!(removed.capture_session_peak, 0.0);
        assert_eq!(removed.received_capture_frames, 0);
        let count = session.handle.producer_count.clone();
        drop(session);
        assert_eq!(count.load(Ordering::Acquire), 0);
        let bytes = reader.join().unwrap();
        let samples = bytes
            .chunks_exact(8)
            .map(|frame| f32::from_le_bytes(frame[..4].try_into().unwrap()))
            .collect::<Vec<_>>();
        for receipt in [&a, &b, &none, &a2, &final_none] {
            assert_eq!(receipt.session_id, "test-session");
            assert!(receipt.output_observed);
        }
        assert!(
            a.cutover_sample < b.cutover_sample
                && b.cutover_sample < none.cutover_sample
                && none.cutover_sample < a2.cutover_sample
        );
        assert!(
            samples[..a.cutover_sample as usize]
                .iter()
                .all(|sample| *sample == 0.0),
            "candidate PCM before commit must not escape"
        );
        assert_eq!(samples[a.cutover_sample as usize], 0.0);
        assert!((samples[a.cutover_sample as usize + 240] - 0.4).abs() < 0.001);
        assert!(
            samples[b.cutover_sample as usize..b.cutover_sample as usize + 480]
                .iter()
                .all(|sample| *sample == 0.0),
            "mute changed at the preparation barrier applies to the first committed B chunk"
        );
        assert!(
            samples[unmuted_b]
                .iter()
                .all(|sample| (*sample - expected_b).abs() < 0.001),
            "unmuted B must reach output with exactly one gain application"
        );
        assert!(
            samples[none.cutover_sample as usize..a2.cutover_sample as usize]
                .iter()
                .all(|sample| *sample == 0.0)
        );
        assert!((samples[boundary as usize - 241] - 0.4).abs() < 0.001);
        assert_eq!(samples[boundary as usize - 1], 0.0);
        assert_eq!(samples[boundary as usize], 0.0);
        assert!(
            (samples[boundary as usize + 240] - 0.4).abs() < 0.001,
            "cancelled handoff must restore old gain envelope"
        );
        assert!(
            samples[final_none.cutover_sample as usize..]
                .iter()
                .all(|sample| *sample == 0.0)
        );
    }
    struct HeldClose {
        started: Option<tokio::sync::oneshot::Sender<()>>,
        release: mpsc::Receiver<()>,
    }
    impl Drop for HeldClose {
        fn drop(&mut self) {
            if let Some(started) = self.started.take() {
                let _ = started.send(());
            }
            // A deterministic driver-close barrier, with its own failure bound.
            let _ = self.release.recv_timeout(Duration::from_secs(3));
        }
    }

    #[tokio::test]
    async fn real_lost_owner_closes_before_exclusive_retry_restore_or_stop() {
        use std::io::Read;
        for outcome in ["retry", "restored", "unavailable", "stop"] {
            let count = Arc::new(AtomicU64::new(0));
            let (pcm_tx, pcm_rx) = mpsc::channel();
            let (close_tx, close_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let initial = prepare_producer_with(
                move || {
                    Ok(ProducerSource {
                        device_id: "microphone:coreaudio:7".into(),
                        device_name: "A".into(),
                        receiver: pcm_rx,
                        stats: Arc::new(AudioCaptureStats::default()),
                        failure: None,
                        stderr_tail: None,
                        stop_cause: None,
                        _owner: Box::new(HeldClose {
                            started: Some(close_tx),
                            release: release_rx,
                        }),
                        #[cfg(debug_assertions)]
                        caption_injector: None,
                    })
                },
                Arc::new(AtomicBool::new(false)),
                count.clone(),
                spawn_owner,
                |_| {},
                false,
            )
            .await
            .unwrap();
            let path = crate::audio::native_audio_fifo_path(&format!(
                "exclusive-bus-{}",
                uuid::Uuid::new_v4()
            ));
            crate::audio::create_native_audio_fifo(&path).unwrap();
            let reader_path = path.clone();
            let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel();
            let reader = thread::spawn(move || {
                let mut file = std::fs::File::open(reader_path).unwrap();
                let mut samples = Vec::new();
                let mut chunk = [0u8; 3840];
                while file.read_exact(&mut chunk).is_ok() {
                    samples.extend(
                        chunk
                            .chunks_exact(8)
                            .map(|bytes| f32::from_le_bytes(bytes[..4].try_into().unwrap())),
                    );
                    let _ = progress_tx.send(samples.len());
                }
                samples
            });
            let session = attach_prepared(
                Some(InitialAudioSource {
                    source: InitialInput::Owned {
                        producer: initial,
                        count: count.clone(),
                    },
                }),
                path,
                None,
                AudioProcessingSettings::default(),
                Duration::from_millis(200),
            );
            tokio::time::timeout(Duration::from_secs(2), progress_rx.recv())
                .await
                .unwrap()
                .unwrap();
            // EOF is real bus input loss. The owner then blocks inside Drop.
            drop(pcm_tx);
            tokio::time::timeout(Duration::from_secs(2), close_rx)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(session.input_state(), NativeAudioInputState::SourceLost);
            assert_eq!(count.load(Ordering::Acquire), 1);
            let request = source_request("exclusive", Some("microphone:coreaudio:7"));
            let coordinator = source_coordinator(&request);
            // Initial session selection is A, even after actual input loss.
            {
                let mut coord = coordinator.lock().unwrap();
                coord.stop("test-session");
                coord.start(
                    "test-session".into(),
                    crate::protocol::SourceSelection {
                        cameras: Vec::new(),
                        microphone_id: request.device_id.clone(),
                        screen_id: None,
                        window_id: None,
                        camera_id: None,
                        test_pattern: false,
                    },
                );
                coord.enable_microphone();
                coord.admit(&request).unwrap();
            }
            let cancellation = coordinator.lock().unwrap().cancellation(&request).unwrap();
            let calls = Arc::new(AtomicU64::new(0));
            let opened = calls.clone();
            let handle = session.switch_handle();
            let task_coord = coordinator.clone();
            let task_count = count.clone();
            let (restore_tx, restore_rx) = tokio::sync::oneshot::channel();
            let restore_tx = Arc::new(std::sync::Mutex::new(Some(restore_tx)));
            let (continue_tx, continue_rx) = tokio::sync::watch::channel(false);
            let task = tokio::spawn(async move {
                handle
                    .replace_with(request, task_coord, cancellation, move |id| {
                        let attempt = opened.fetch_add(1, Ordering::AcqRel);
                        let count = task_count.clone();
                        let restore_tx = restore_tx.clone();
                        let mut continue_rx = continue_rx.clone();
                        async move {
                            assert_eq!(
                                count.load(Ordering::Acquire),
                                0,
                                "no open while the exact prior owner is closing"
                            );
                            if outcome != "retry" && attempt == 0 {
                                anyhow::bail!("Target open refused");
                            }
                            if outcome == "unavailable" {
                                anyhow::bail!("Restore refused");
                            }
                            if outcome == "stop" {
                                if let Some(sender) = restore_tx.lock().unwrap().take() {
                                    let _ = sender.send(());
                                }
                                while !*continue_rx.borrow() {
                                    continue_rx.changed().await.unwrap();
                                }
                            }
                            Ok(paced_test_producer(&id, 0.65, count, None).await)
                        }
                    })
                    .await
            });
            // Observe the release generation through actual PCM progress, not a sleep.
            while session.status().generation == 0 {
                tokio::time::timeout(Duration::from_secs(2), progress_rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert_eq!(calls.load(Ordering::Acquire), 0);
            release_tx.send(()).unwrap();
            if outcome == "stop" {
                tokio::time::timeout(Duration::from_secs(2), restore_rx)
                    .await
                    .unwrap()
                    .unwrap();
                coordinator.lock().unwrap().stop("test-session");
                session.request_stop();
                continue_tx.send(true).unwrap();
            }
            let result = tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap();
            let status = session.status();
            if outcome == "retry" {
                assert!(result.is_ok());
            } else {
                assert!(result.is_err());
            }
            if outcome == "restored" {
                let snapshot = coordinator
                    .lock()
                    .unwrap()
                    .snapshot("test-session")
                    .unwrap();
                let operation = snapshot.last_operation.unwrap();
                assert_eq!(
                    operation.previous_source,
                    crate::live_source_switch::SourcePreservation::Restored
                );
                assert_eq!(
                    operation.stage,
                    crate::live_source_switch::SwitchStage::Failed
                );
            }
            if outcome == "retry" || outcome == "restored" {
                assert!(status.selected_input);
                assert_eq!(session.input_state(), NativeAudioInputState::Live);
                assert!(status.last_commit.as_ref().unwrap().output_observed);
            } else {
                assert!(!status.selected_input);
            }
            session.request_stop();
            drop(session);
            let samples = reader.join().unwrap();
            assert_eq!(count.load(Ordering::Acquire), 0);
            if outcome == "retry" || outcome == "restored" {
                let boundary = status.last_commit.unwrap().cutover_sample as usize;
                assert!(samples[..boundary].iter().all(|sample| *sample == 0.0));
                assert!((samples[boundary + 240] - 0.65).abs() < 0.001);
            } else {
                assert!(samples.iter().all(|sample| *sample == 0.0));
            }
        }
    }

    #[test]
    fn readiness_evidence_counts_what_the_bus_could_not_accept() {
        // Plan 195 S1: the failure reason says what arrived, so the next
        // support bundle separates "nothing" from "stale" from "future-dated".
        let mut evidence = ReadinessEvidence::default();
        assert_eq!(evidence.summary(), "0 frames received");
        let opened_at = Instant::now() - Duration::from_millis(1_210);
        let now = Instant::now();
        let mut stale = frame(0.1, 24_000);
        stale.captured_at = now - Duration::from_millis(2_480);
        assert_eq!(
            evidence.judge(&stale, now, opened_at, false),
            ReadinessVerdict::Stale
        );
        let mut staler = frame(0.1, 480);
        staler.captured_at = now - Duration::from_millis(3_000);
        assert_eq!(
            evidence.judge(&staler, now, opened_at, false),
            ReadinessVerdict::Stale
        );
        let summary = evidence.summary();
        assert_eq!(
            summary,
            "2 frames received, all stale (newest 2480 ms old), largest packet 500 ms, first after 1210 ms",
            "{summary}"
        );
        let mut ahead = frame(0.1, 480);
        ahead.captured_at = now + Duration::from_millis(30);
        assert_eq!(
            evidence.judge(&ahead, now, opened_at, false),
            ReadinessVerdict::FutureDated
        );
        let mut malformed = frame(0.1, 480);
        malformed.sample_rate = 44_100;
        assert_eq!(
            evidence.judge(&malformed, now, opened_at, false),
            ReadinessVerdict::Malformed
        );
        let mut fresh = frame(0.1, 480);
        fresh.captured_at = now - Duration::from_millis(5);
        assert_eq!(
            evidence.judge(&fresh, now, opened_at, true),
            ReadinessVerdict::Withheld
        );
        assert_eq!(
            evidence.judge(&fresh, now, opened_at, false),
            ReadinessVerdict::Fresh
        );
        let summary = evidence.summary();
        assert_eq!(
            summary,
            "6 frames received, 2 stale (newest 2480 ms old), 1 future-dated (up to 30 ms ahead), 1 malformed, 1 withheld by VIDEORC_TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_MS, largest packet 500 ms, first after 1210 ms",
            "{summary}"
        );
    }

    #[test]
    fn directshow_microphones_get_the_laptop_readiness_budget() {
        // Plan 195 S2: DirectShow 10 s, everything else 2 s.
        assert_eq!(
            microphone_readiness_budget(&crate::audio::windows_dshow_microphone_device_id(
                "Digital Microphone (2- Cirrus Logic High Definition Audio)"
            )),
            Duration::from_secs(10)
        );
        assert_eq!(
            microphone_readiness_budget("microphone:coreaudio:42"),
            Duration::from_secs(2)
        );
        assert_eq!(
            microphone_readiness_budget(
                "microphone:pulse:alsa_input.pci-0000_02_00.3.HiFi__Mic__source"
            ),
            Duration::from_secs(2)
        );
        assert_eq!(
            microphone_readiness_budget("microphone:avfoundation-uid:6465736b"),
            Duration::from_secs(2)
        );
        assert_eq!(DSHOW_MICROPHONE_READINESS_BUDGET, Duration::from_secs(10));
        assert_eq!(readiness_budget_label(Duration::from_secs(10)), "10s");
        assert_eq!(readiness_budget_label(Duration::from_millis(2_500)), "2.5s");
    }

    #[test]
    fn capture_worker_test_faults_need_the_smoke_rpc_gate() {
        // Plan 195 Part W: inert without the gate, parsed with it, and a
        // malformed delay is an error the tester sees.
        let off = CaptureWorkerTestFaults::default();
        assert_eq!(capture_worker_test_faults(None, None, None), Ok(off));
        assert_eq!(
            capture_worker_test_faults(None, Some("6000"), Some("1")),
            Ok(off)
        );
        assert_eq!(
            capture_worker_test_faults(Some("0"), Some("6000"), Some("1")),
            Ok(off)
        );
        assert_eq!(
            capture_worker_test_faults(Some("1"), Some("6000"), None),
            Ok(CaptureWorkerTestFaults {
                first_pcm_delay: Some(Duration::from_millis(6_000)),
                fail: false,
            })
        );
        assert_eq!(
            capture_worker_test_faults(Some("1"), None, Some("1")),
            Ok(CaptureWorkerTestFaults {
                first_pcm_delay: None,
                fail: true,
            })
        );
        assert_eq!(
            capture_worker_test_faults(Some("1"), Some(""), Some("0")),
            Ok(off)
        );
        let error = capture_worker_test_faults(Some("1"), Some("six"), None).unwrap_err();
        assert!(
            error.contains("VIDEORC_TEST_CAPTURE_WORKER_FIRST_PCM_DELAY_MS")
                && error.contains("six"),
            "{error}"
        );
        let policy = ReadinessPolicy::for_worker(
            "microphone:coreaudio:1",
            CaptureWorkerTestFaults {
                first_pcm_delay: Some(Duration::from_secs(6)),
                fail: true,
            },
        );
        assert_eq!(policy.withhold_first_pcm, Some(Duration::from_secs(6)));
        assert!(
            policy
                .fail_with
                .unwrap()
                .contains("VIDEORC_TEST_CAPTURE_WORKER_FAIL=1")
        );
    }

    /// A producer that sends nothing until `release` is signaled, then fresh
    /// 10 ms frames; `stop` ends it. The first frame is a channel, not a
    /// sleep, so a loaded runner cannot slide it across a readiness deadline.
    fn gated_fresh_source(
        release: mpsc::Receiver<()>,
        closed: mpsc::Sender<()>,
    ) -> (ProducerSource, Arc<AtomicBool>) {
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let producer_stop = stop.clone();
        thread::spawn(move || {
            if release.recv().is_err() {
                return;
            }
            while !producer_stop.load(Ordering::Acquire) {
                let mut packet = frame(0.3, 480);
                packet.captured_at = Instant::now();
                if sender.send(packet).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let mut source = fake_source(receiver, closed);
        source.device_id = "microphone:windows-dshow:test".into();
        (source, stop)
    }

    /// The owner closes the source first, then drops the permit (see
    /// `cancelled_open_and_ready_handoffs_close_the_owned_source_before_releasing_capacity`).
    /// Waiting only on source-close races the permit on a loaded Windows runner.
    fn assert_source_closed_and_capacity_released(
        count: &AtomicU64,
        closed_rx: &mpsc::Receiver<()>,
    ) {
        closed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("source close");
        assert!(
            wait_for_producer_cleanup(count, Instant::now() + Duration::from_secs(2)),
            "owner capacity stayed held after the source closed"
        );
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    fn stop_gated_source(stop_slot: &std::sync::Mutex<Option<Arc<AtomicBool>>>) {
        if let Some(stop) = stop_slot.lock().unwrap().take() {
            stop.store(true, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn a_slow_first_frame_passes_inside_its_budget_and_fails_outside_it() {
        // Plan 195 S2, scaled: the first frame is held on a channel until the
        // test releases it. A 1.5 s budget (the DirectShow shape) accepts a
        // frame that arrives after the open; a 300 ms budget with no frame
        // reports the budget and that nothing arrived.
        let count = Arc::new(AtomicU64::new(0));
        let (closed_tx, closed_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let opened_tx = std::sync::Mutex::new(Some(opened_tx));
        let stop_slot: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
        let opened_stop = stop_slot.clone();
        let task_count = count.clone();
        let task = tokio::spawn(async move {
            prepare_producer_in(
                SourceRole::Microphone,
                move || {
                    let (source, stop) = gated_fresh_source(release_rx, closed_tx);
                    *opened_stop.lock().unwrap() = Some(stop);
                    Ok(source)
                },
                Arc::new(AtomicBool::new(false)),
                task_count,
                spawn_owner,
                move |phase| {
                    if phase == OwnerPhase::BeforeOpened
                        && let Some(tx) = opened_tx.lock().unwrap().take()
                    {
                        let _ = tx.send(());
                    }
                },
                Some(ReadinessPolicy {
                    budget: Duration::from_millis(1_500),
                    withhold_first_pcm: None,
                    fail_with: None,
                }),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), opened_rx)
            .await
            .expect("owner opened")
            .expect("opened handoff");
        assert!(
            !task.is_finished(),
            "readiness must still be waiting for the first frame"
        );
        release_tx.send(()).unwrap();
        let producer = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("readiness after release")
            .expect("prepare task")
            .expect("a 1.5 s budget must accept a frame after the open");
        drop(producer);
        stop_gated_source(&stop_slot);
        assert_source_closed_and_capacity_released(&count, &closed_rx);

        let count = Arc::new(AtomicU64::new(0));
        let (closed_tx, closed_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let stop_slot: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
        let opened_stop = stop_slot.clone();
        let result = prepare_producer_in(
            SourceRole::Microphone,
            move || {
                let (source, stop) = gated_fresh_source(release_rx, closed_tx);
                *opened_stop.lock().unwrap() = Some(stop);
                Ok(source)
            },
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            Some(ReadinessPolicy {
                budget: Duration::from_millis(300),
                withhold_first_pcm: None,
                fail_with: None,
            }),
        )
        .await;
        drop(release_tx);
        let error = match result {
            Ok(_) => panic!("a 300 ms budget must not accept a microphone that never delivered"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.starts_with(
                "The microphone did not deliver fresh PCM within 0.3s: 0 frames received"
            ),
            "{error}"
        );
        stop_gated_source(&stop_slot);
        assert_source_closed_and_capacity_released(&count, &closed_rx);
    }

    #[tokio::test]
    async fn the_injected_first_pcm_delay_holds_readiness_and_the_injected_failure_ends_it() {
        // Part W, W3 cases B and C on the real path minus the worker binary.
        // Fresh frames are available at the open; the injected delay must
        // hold readiness until it expires, then the owner becomes ready.
        let count = Arc::new(AtomicU64::new(0));
        let (closed_tx, closed_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let opened_tx = std::sync::Mutex::new(Some(opened_tx));
        let stop_slot: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
        let opened_stop = stop_slot.clone();
        let task_count = count.clone();
        let started = Instant::now();
        let task = tokio::spawn(async move {
            prepare_producer_in(
                SourceRole::Microphone,
                move || {
                    let (source, stop) = gated_fresh_source(release_rx, closed_tx);
                    *opened_stop.lock().unwrap() = Some(stop);
                    release_tx.send(()).unwrap();
                    Ok(source)
                },
                Arc::new(AtomicBool::new(false)),
                task_count,
                spawn_owner,
                move |phase| {
                    if phase == OwnerPhase::BeforeOpened
                        && let Some(tx) = opened_tx.lock().unwrap().take()
                    {
                        let _ = tx.send(());
                    }
                },
                Some(ReadinessPolicy {
                    budget: Duration::from_secs(2),
                    withhold_first_pcm: Some(Duration::from_millis(400)),
                    fail_with: None,
                }),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), opened_rx)
            .await
            .expect("owner opened")
            .expect("opened handoff");
        assert!(
            !task.is_finished(),
            "the injected first-PCM delay must still be holding readiness"
        );
        let producer = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("readiness after withhold")
            .expect("prepare task")
            .expect("withheld frames must become ready once the delay expires");
        assert!(
            started.elapsed() >= Duration::from_millis(390),
            "{:?}",
            started.elapsed()
        );
        drop(producer);
        stop_gated_source(&stop_slot);
        assert_source_closed_and_capacity_released(&count, &closed_rx);

        let (closed_tx, closed_rx) = mpsc::channel();
        let (_keep_tx, receiver) = mpsc::channel();
        let result = prepare_producer_in(
            SourceRole::Microphone,
            move || Ok(fake_source(receiver, closed_tx)),
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            Some(ReadinessPolicy {
                budget: Duration::from_secs(2),
                withhold_first_pcm: None,
                fail_with: Some(INJECTED_WORKER_READINESS_FAILURE),
            }),
        )
        .await;
        let error = match result {
            Ok(_) => panic!("an injected failure must not become ready"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("VIDEORC_TEST_CAPTURE_WORKER_FAIL=1"),
            "{error}"
        );
        assert!(
            crate::audio_capture_adapter::worker_start_failure_kind(&anyhow::anyhow!(
                error.clone()
            ))
            .is_none(),
            "an injected failure drives the backup capture, never silence"
        );
        assert_source_closed_and_capacity_released(&count, &closed_rx);
    }

    #[test]
    fn readiness_failure_reason_keeps_the_first_sentence_then_the_evidence_and_worker_tail() {
        let (_tx, receiver) = mpsc::channel();
        let (closed_tx, _closed_rx) = mpsc::channel();
        let mut source = fake_source(receiver, closed_tx);
        let evidence = ReadinessEvidence::default();
        assert_eq!(
            readiness_failure_reason(&source, Duration::from_secs(10), &evidence, false),
            "The microphone did not deliver fresh PCM within 10s: 0 frames received."
        );
        assert_eq!(
            readiness_failure_reason(&source, Duration::from_millis(2_500), &evidence, true),
            "The microphone stopped before readiness: 0 frames received."
        );
        // A worker that accepted and dropped packets before the bus saw any,
        // plus its last stderr lines, with the device redacted.
        source.stats.record_captured_frames(960);
        source.stats.record_dropped_frames(24_000);
        let mut tail =
            crate::audio_capture_adapter::WorkerStderrTail::new(vec!["Test microphone".into()]);
        tail.push("[dshow @ 0x1] real-time buffer [Test microphone] [audio input] too full");
        source.stderr_tail = Some(Arc::new(std::sync::Mutex::new(tail)));
        let reason = readiness_failure_reason(&source, Duration::from_secs(2), &evidence, false);
        assert_eq!(
            reason,
            "The microphone did not deliver fresh PCM within 2s: 0 frames received; capture worker passed 960 and dropped 24000 PCM frames. Worker stderr: [dshow @ 0x1] real-time buffer [<device>] [audio input] too full",
            "{reason}"
        );
        // The platform's own failure leads when the worker died.
        let failure: ProducerFailure = Arc::new(std::sync::Mutex::new(Some(
            "Capture PCM read failed: broken pipe".to_string(),
        )));
        source.failure = Some(failure);
        let reason = readiness_failure_reason(&source, Duration::from_secs(2), &evidence, true);
        assert!(
            reason.starts_with(
                "Capture PCM read failed: broken pipe (0 frames received; capture worker passed 960 and dropped 24000 PCM frames) Worker stderr: "
            ),
            "{reason}"
        );
    }

    #[tokio::test]
    async fn stale_only_producer_fails_readiness_with_its_counts_inside_the_budget() {
        // A producer whose every frame is older than `MAX_FRAME_AGE` never
        // becomes ready; the reason carries the budget and the counts, and the
        // owner's deadline reports before the caller's outer wait.
        let count = Arc::new(AtomicU64::new(0));
        let (closed_tx, closed_rx) = mpsc::channel();
        let started = Instant::now();
        let result = prepare_producer_in(
            SourceRole::Microphone,
            move || {
                let (sender, receiver) = mpsc::channel();
                for _ in 0..3 {
                    let mut stale = frame(0.2, 480);
                    stale.captured_at = Instant::now() - MAX_FRAME_AGE - Duration::from_millis(500);
                    sender.send(stale).unwrap();
                }
                // Keep the sender alive past readiness so the loop sees a
                // deadline, not a disconnect.
                std::mem::forget(sender);
                Ok(fake_source(receiver, closed_tx))
            },
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            Some(ReadinessPolicy {
                budget: Duration::from_millis(300),
                withhold_first_pcm: None,
                fail_with: None,
            }),
        )
        .await;
        let error = match result {
            Ok(_) => panic!("a stale-only producer must not become ready"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.starts_with(
                "The microphone did not deliver fresh PCM within 0.3s: 3 frames received, all stale (newest "
            ),
            "{error}"
        );
        assert!(error.contains("largest packet 10 ms"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        closed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn failed_readiness_waits_for_actual_owner_close_before_returning() {
        let count = Arc::new(AtomicU64::new(0));
        let (close_tx, close_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let task_count = count.clone();
        let task = tokio::spawn(async move {
            prepare_producer_with(
                move || {
                    let (tx, rx) = mpsc::channel();
                    drop(tx);
                    Ok(ProducerSource {
                        device_id: "A".into(),
                        device_name: "A".into(),
                        receiver: rx,
                        stats: Arc::new(AudioCaptureStats::default()),
                        failure: None,
                        stderr_tail: None,
                        stop_cause: None,
                        _owner: Box::new(HeldClose {
                            started: Some(close_tx),
                            release: release_rx,
                        }),
                        #[cfg(debug_assertions)]
                        caption_injector: None,
                    })
                },
                Arc::new(AtomicBool::new(false)),
                task_count,
                spawn_owner,
                |_| {},
                true,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), close_rx)
            .await
            .unwrap()
            .unwrap();
        assert!(!task.is_finished());
        assert_eq!(count.load(Ordering::Acquire), 1);
        release_tx.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn failed_initial_open_cannot_escape_platform_capacity_via_a_silence_bus_pool() {
        let platform = Arc::new(AtomicU64::new(0));
        let initial = Arc::new(AtomicU64::new(0));
        let silent_bus = Arc::new(AtomicU64::new(0));
        let stuck_initial = ProducerPermit::acquire_in(initial.clone(), platform.clone()).unwrap();
        let active_b = ProducerPermit::acquire_in(silent_bus.clone(), platform.clone()).unwrap();
        for _ in 0..50 {
            assert!(ProducerPermit::acquire_in(silent_bus.clone(), platform.clone()).is_err());
        }
        assert_eq!(platform.load(Ordering::Acquire), 2);
        drop(stuck_initial);
        let candidate_c = ProducerPermit::acquire_in(silent_bus.clone(), platform.clone()).unwrap();
        assert_eq!(platform.load(Ordering::Acquire), 2);
        drop(candidate_c);
        drop(active_b);
        assert_eq!(platform.load(Ordering::Acquire), 0);
    }
}

/// Plan 069 S2: the bus mixes a system source. These tests pin the mic-only
/// write path to golden bytes captured before the mixer existed.
#[cfg(test)]
mod mix_tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn trace_snapshot(cursor: u64, overlap: u64) -> MixCounterSnapshot {
        MixCounterSnapshot {
            cursor,
            microphone: AudioBusCounters::default(),
            microphone_losses: BusLosses {
                discarded_overlap: overlap,
                ..BusLosses::default()
            },
            system: None,
            diagnostics: BusDiagnostics::default(),
        }
    }

    fn trace_delivery(role: usize, ordinal: u64, end: u64, frames: u64) -> MixDeliveryRecord {
        MixDeliveryRecord {
            role,
            ordinal,
            intended_end_frame: end,
            frames,
            device_timestamp_us: end * 1_000 / 48 + 5_000_000,
            post_send_us: Some(end * 1_000 / 48 + 5),
            send_lateness_us: Some(5),
        }
    }

    fn trace_write(ordinal: u64, from: u64, to: u64) -> MixWriteRecord {
        MixWriteRecord {
            ordinal,
            preceding_after: None,
            before: trace_snapshot(from, 0),
            after: trace_snapshot(to, 0),
            publication_checkpoint_us: Some(to * 1_000 / 48),
            stale_from_frame: None,
        }
    }

    #[test]
    fn mix_trace_distinguishes_delivery_associations_with_equal_summary_maxima() {
        let epoch = Instant::now();
        let mut observations = [
            MixTestObservation::new(epoch, Duration::from_millis(50)),
            MixTestObservation::new(epoch, Duration::from_millis(50)),
        ];
        for (index, observation) in observations.iter_mut().enumerate() {
            observation.trace = Some(MixWindowTrace::new(0, 960));
            for packet in 0..2 {
                let end = epoch + Duration::from_millis((packet + 1) * 10);
                let lag = if packet == index as u64 { 60 } else { 5 };
                observation.delivered(
                    SourceRole::Microphone,
                    end,
                    480,
                    5_000_000 + packet * 10_000,
                    end + Duration::from_millis(lag),
                );
            }
        }
        assert_eq!(
            observations[0].delivery[0].max_send_lateness_us,
            observations[1].delivery[0].max_send_lateness_us
        );
        let a = observations[0].trace.as_ref().unwrap().value(&[]);
        let b = observations[1].trace.as_ref().unwrap().value(&[]);
        assert_eq!(a["deliveries"][0]["sendLatenessUs"], 60_000);
        assert_eq!(b["deliveries"][1]["sendLatenessUs"], 60_000);
        assert_eq!(a["deliveries"][0]["intendedEndFrame"], 480);
        assert_eq!(a["deliveries"][0]["deviceTimestampUs"], 5_000_000);
        assert_ne!(
            a["deliveries"], b["deliveries"],
            "maxima cannot identify the late packet"
        );
        assert_eq!(a["globalCausalOrderKnown"], false);
    }

    #[test]
    fn mix_trace_preserves_ingest_losses_between_completed_writes() {
        let epoch = Instant::now();
        let mut observation = MixTestObservation::new(epoch, Duration::from_millis(50));
        observation.trace = Some(MixWindowTrace::new(480, 960));
        observation.completed(trace_snapshot(0, 0), trace_snapshot(480, 0), None, epoch);
        observation.completed(
            trace_snapshot(480, 480),
            trace_snapshot(960, 480),
            None,
            epoch,
        );
        observation.completed(
            trace_snapshot(960, 480),
            trace_snapshot(1_440, 480),
            Some(1),
            epoch,
        );
        let trace = observation.trace.as_ref().unwrap().value(&[]);
        let intersecting = &trace["writes"][1];
        assert_eq!(intersecting["position"], "intersecting");
        assert_eq!(
            intersecting["precedingCompletedAfter"]["microphoneLosses"]["overlap"],
            0
        );
        assert_eq!(
            intersecting["currentBefore"]["microphoneLosses"]["overlap"],
            480
        );
        assert_eq!(
            intersecting["currentAfter"]["microphoneLosses"]["overlap"],
            480
        );
        assert_eq!(trace["writes"][0]["position"], "predecessor");
        assert_eq!(trace["writes"][2]["position"], "successor");
        assert_eq!(trace["writes"][2]["staleFromFrame"], 961);
        assert_eq!(trace["writePredecessorObserved"], true);
    }

    #[test]
    fn mix_trace_selects_capture_window_and_counts_excluded_boundary_rows() {
        let mut trace = MixWindowTrace::new(480, 960);
        for role in 0..2 {
            for (ordinal, end) in [240, 480, 720, 960, 1_200, 1_440].into_iter().enumerate() {
                trace.delivered(trace_delivery(role, ordinal as u64 + 1, end, 240));
            }
        }
        for (ordinal, from) in [0, 240, 480, 720, 960, 1_200].into_iter().enumerate() {
            trace.completed(trace_write(ordinal as u64 + 1, from, from + 240));
        }
        let value = trace.value(&[]);
        assert_eq!(value["eligibleDeliveries"], 8);
        assert_eq!(value["excludedDeliveries"], 4);
        assert_eq!(value["eligibleWrites"], 4);
        assert_eq!(value["excludedWrites"], 2);
        let rows = value["deliveries"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row["position"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "predecessor",
                "intersecting",
                "intersecting",
                "successor",
                "predecessor",
                "intersecting",
                "intersecting",
                "successor"
            ]
        );
        assert!(
            rows.iter()
                .all(|row| row["deviceTimestampUs"].as_u64().unwrap() > 5_000_000)
        );
        assert_eq!(rows[0]["intendedEndFrame"], 480);
        assert_eq!(
            value["deliveryPredecessorObserved"],
            serde_json::json!([true, true])
        );
        assert_eq!(
            value["deliverySuccessorObserved"],
            serde_json::json!([true, true])
        );
        assert!(value["writes"][0]["precedingCompletedAfter"].is_null());
    }

    #[test]
    fn mix_trace_caps_include_both_roles_and_every_eligible_omission() {
        let mut trace = MixWindowTrace::new(0, 10_000);
        for ordinal in 1..=256 {
            trace.delivered(trace_delivery(ordinal as usize % 2, ordinal, ordinal, 1));
            trace.completed(trace_write(ordinal, ordinal - 1, ordinal));
        }
        assert_eq!(trace.deliveries.len(), MIX_TRACE_RECORD_CAP);
        assert_eq!(trace.writes.len(), MIX_TRACE_RECORD_CAP);
        assert_eq!(trace.omitted_deliveries, 0);
        assert_eq!(trace.omitted_writes, 0);
        trace.delivered(trace_delivery(0, 257, 257, 1));
        trace.completed(trace_write(257, 256, 257));
        let value = trace.value(&[]);
        assert_eq!(value["eligibleDeliveries"], 257);
        assert_eq!(value["omittedDeliveries"], 1);
        assert_eq!(value["eligibleWrites"], 257);
        assert_eq!(value["omittedWrites"], 1);
        assert_eq!(value["completeDeliveryRetention"], false);
        assert_eq!(value["completeWriteRetention"], false);
        assert_eq!(
            value["deliveryPredecessorObserved"],
            serde_json::json!([false, false])
        );
        assert_eq!(value["writes"][255]["ordinal"], 256);
    }

    #[test]
    fn mix_trace_rolling_candidates_remain_fixed_when_another_role_fills_the_cap() {
        let mut trace = MixWindowTrace::new(100, 10_000);
        for ordinal in 1..=256 {
            trace.delivered(trace_delivery(0, ordinal, 200 + ordinal, 1));
        }
        for ordinal in 1..=99 {
            trace.delivered(trace_delivery(1, ordinal, ordinal, 1));
        }
        assert_eq!(trace.deliveries.len(), MIX_TRACE_RECORD_CAP);
        assert!(trace.delivery_predecessor[0].is_none());
        let pending = trace.delivery_predecessor[1].unwrap();
        assert_eq!(
            pending.ordinal, 99,
            "only the latest excluded candidate survives"
        );
        assert_eq!(pending.intended_end_frame, 99);
        assert_eq!(trace.excluded_deliveries, 99);
        assert_eq!(
            trace.omitted_deliveries, 0,
            "excluded candidates are not eligible omissions"
        );
        trace.delivered(trace_delivery(1, 100, 101, 1));
        assert!(trace.delivery_predecessor.iter().all(Option::is_none));
        assert_eq!(trace.deliveries.len(), MIX_TRACE_RECORD_CAP);
        assert_eq!(
            trace.eligible_deliveries, 258,
            "promoted boundary plus intersecting row"
        );
        assert_eq!(trace.omitted_deliveries, 2);
        assert_eq!(trace.excluded_deliveries, 98);
        assert_eq!(trace.delivery_predecessor_observed[1], Some(true));
        for ordinal in 1..=100 {
            trace.completed(trace_write(ordinal, ordinal - 1, ordinal));
        }
        assert!(trace.writes.is_empty());
        assert_eq!(trace.write_predecessor.unwrap().ordinal, 100);
        trace.completed(trace_write(101, 100, 101));
        assert!(trace.write_predecessor.is_none());
        assert_eq!(trace.writes.len(), 2);
        assert_eq!(trace.writes[0].1.ordinal, 100);
        assert_eq!(trace.writes[1].1.ordinal, 101);
        assert_eq!(trace.excluded_writes, 99);
    }

    #[test]
    fn mix_trace_zero_ranges_distinguish_channels_and_close_at_window_end() {
        let trace = MixWindowTrace::new(1, 10);
        let mut samples = vec![0.2; 20];
        for frame in [1, 2, 9] {
            samples[frame * 2] = 0.0;
        }
        for frame in [0, 4, 5, 6] {
            samples[frame * 2 + 1] = 0.0;
        }
        let value = trace.zero_ranges(&samples);
        assert_eq!(
            value["ranges"],
            serde_json::json!([
                {"channel":"left", "from":1, "to":3},
                {"channel":"left", "from":9, "to":10},
                {"channel":"right", "from":4, "to":7}
            ])
        );
        assert_eq!(value["complete"], true);
        assert_eq!(value["missingFramesPerChannel"], 0);
    }

    #[test]
    fn mix_trace_zero_range_cap_is_shared_and_reports_overflow() {
        let trace = MixWindowTrace::new(0, 64);
        let mut samples = vec![0.2; 128];
        for frame in (0..64).step_by(2) {
            samples[frame * 2] = 0.0;
            samples[frame * 2 + 1] = 0.0;
        }
        let exact = trace.zero_ranges(&samples);
        assert_eq!(exact["ranges"].as_array().unwrap().len(), 64);
        assert_eq!(exact["omittedRanges"], 0);
        let trace = MixWindowTrace::new(0, 66);
        samples.extend_from_slice(&[0.0, 0.0, 0.2, 0.2]);
        let overflow = trace.zero_ranges(&samples);
        assert_eq!(overflow["ranges"].as_array().unwrap().len(), 64);
        assert_eq!(overflow["eligibleRanges"], 66);
        assert_eq!(overflow["omittedRanges"], 2);
        assert_eq!(overflow["complete"], false);
    }

    #[test]
    fn mix_trace_missing_pcm_and_unobserved_boundaries_stay_unknown() {
        let mut trace = MixWindowTrace::new(2, 6);
        let absent = trace.zero_ranges(&[]);
        assert_eq!(absent["missingFramesPerChannel"], 4);
        assert_eq!(absent["eligibleRanges"], 0);
        assert_eq!(absent["complete"], false);
        let partial = trace.zero_ranges(&[0.2, 0.2, 0.2, 0.2, 0.0, 0.0, 0.0]);
        assert_eq!(
            partial["ranges"],
            serde_json::json!([
                {"channel":"left", "from":2, "to":3}, {"channel":"right", "from":2, "to":3}
            ])
        );
        assert_eq!(partial["missingFramesPerChannel"], 3);
        assert_eq!(partial["trailingUnpairedSample"], true);
        assert!(trace.value(&[])["writePredecessorObserved"].is_null());
        trace.completed(trace_write(1, 2, 3));
        assert_eq!(trace.value(&[])["writePredecessorObserved"], false);
        assert!(trace.value(&[])["writes"][0]["precedingCompletedAfter"].is_null());
        assert_eq!(trace.value(&[])["writeSuccessorObserved"], false);
    }

    #[test]
    fn mix_trace_default_retains_no_individual_records() {
        let epoch = Instant::now();
        let mut observation = MixTestObservation::new(epoch, Duration::from_millis(50));
        observation.delivered(
            SourceRole::Microphone,
            epoch + Duration::from_millis(10),
            480,
            5_000_000,
            epoch + Duration::from_millis(20),
        );
        observation.completed(trace_snapshot(0, 0), trace_snapshot(480, 0), None, epoch);
        assert!(observation.trace.is_none());
        assert_eq!(
            observation.value()["individualDeliveryTimelineRetained"],
            false
        );
        assert_eq!(
            observation.value()["individualChunkTimelineRetained"],
            false
        );
        assert_eq!(observation.delivery[0].packets, 1);
        assert_eq!(observation.completed_chunks, 1);
    }

    #[test]
    fn mix_trace_serializes_exact_large_integers_with_a_bounded_payload() {
        let mut trace = MixWindowTrace::new(0, u64::MAX);
        let losses = BusLosses {
            dropped_ahead_of_cap: u64::MAX,
            dropped_output_behind: u64::MAX,
            dropped_malformed: u64::MAX,
            producer_queue_full: u64::MAX,
            discarded_stale: u64::MAX,
            discarded_before_epoch: u64::MAX,
            discarded_overlap: u64::MAX,
            discarded_duplicate: u64::MAX,
            discarded_behind_cap: u64::MAX,
            stale_written: u64::MAX,
            began_late: u64::MAX,
        };
        let counters = AudioBusCounters {
            captured_frames: u64::MAX,
            generated_frames: u64::MAX,
            discarded_frames: u64::MAX,
            dropped_frames: u64::MAX,
        };
        let snapshot = MixCounterSnapshot {
            cursor: u64::MAX,
            microphone: counters,
            microphone_losses: losses,
            system: Some((counters, losses)),
            diagnostics: BusDiagnostics {
                max_write_stall: Duration::from_micros(u64::MAX),
                max_lateness: Duration::from_micros(u64::MAX),
            },
        };
        for ordinal in 1..=256 {
            let mut delivery = trace_delivery(ordinal as usize % 2, ordinal, ordinal, 1);
            delivery.device_timestamp_us = u64::MAX;
            delivery.post_send_us = Some(u64::MAX);
            delivery.send_lateness_us = Some(u64::MAX);
            trace.delivered(delivery);
            trace.completed(MixWriteRecord {
                ordinal,
                preceding_after: Some(snapshot),
                before: MixCounterSnapshot {
                    cursor: ordinal - 1,
                    ..snapshot
                },
                after: MixCounterSnapshot {
                    cursor: ordinal,
                    ..snapshot
                },
                publication_checkpoint_us: Some(u64::MAX),
                stale_from_frame: Some(u64::MAX),
            });
        }
        let encoded = serde_json::to_vec(&trace.value(&[])).unwrap();
        assert!(
            encoded.len() <= MIX_TRACE_JSON_LIMIT,
            "{} bytes",
            encoded.len()
        );
        let decoded: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            decoded["deliveries"][0]["deviceTimestampUs"].as_u64(),
            Some(u64::MAX)
        );
        assert_eq!(
            decoded["writes"][0]["precedingCompletedAfter"]["system"]["losses"]["overlap"].as_u64(),
            Some(u64::MAX)
        );
        assert_eq!(
            decoded["writes"][0]["publicationCheckpointUs"].as_u64(),
            Some(u64::MAX)
        );
        assert_eq!(decoded["jsonByteLimit"], MIX_TRACE_JSON_LIMIT);
    }

    #[test]
    fn level_windows_keep_the_loudest_sample_and_the_rms_until_taken() {
        let mut window = LevelWindow::default();
        assert_eq!(window.take(), None, "no samples, no reading");
        window.add(ChunkLevels::of(&[0.5, -0.5, 0.5, -0.5]));
        window.add(ChunkLevels::of(&[0.25, -1.0, 0.0, 0.0]));
        let reading = window.take().expect("a reading");
        assert!(
            reading.peak_db.abs() < 1.0e-6,
            "peak is the loudest sample: {reading:?}"
        );
        let mean_square = (4.0 * 0.25 + 0.0625 + 1.0) / 8.0_f64;
        assert!(
            (reading.rms_db - (10.0 * mean_square.log10()) as f32).abs() < 1.0e-4,
            "{reading:?}"
        );
        assert_eq!(window.take(), None, "taking empties the window");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn level_windows_read_the_mic_before_the_sum_and_the_mix_as_written() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 96_000, 512, |_| (0.6, 0.6));
        let (bus, evidence) = start_observed_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
            None,
        )
        .await;
        set_mix_window(&evidence, 36_000, 60_000);
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 96_000, 960, |_| (0.7, -0.3)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        let levels_handle = bus.session.switch_handle();
        // Let the attach ramp settle, then read one steady window.
        bus.wait_for_frames(36_000).await;
        let _ = levels_handle.take_levels();
        bus.wait_for_frames(60_000).await;
        let levels = levels_handle.take_levels();
        let (bytes, _) = bus.finish();
        report_mix_evidence(
            "level-windows",
            &evidence,
            &decode(&bytes),
            (LIMITER_CEILING, LIMITER_CEILING * 0.3 / 1.3),
            1.0e-4,
        );

        let microphone = levels.microphone.expect("a microphone reading");
        let mic_db = 20.0 * 0.6_f32.log10();
        assert!((microphone.peak_db - mic_db).abs() < 0.05, "{levels:?}");
        assert!((microphone.rms_db - mic_db).abs() < 0.05, "{levels:?}");
        let system_audio = levels.system_audio.expect("a system-audio reading");
        assert!(
            (system_audio.peak_db - 20.0 * 0.7_f32.log10()).abs() < 0.05,
            "the system reading is its gained contribution: {levels:?}"
        );
        let master = levels.master.expect("a master reading");
        assert!(
            master.peak_db <= 20.0 * LIMITER_CEILING.log10() + 0.01,
            "the mix never passes the limiter ceiling: {levels:?}"
        );
        assert!(
            levels.master_clipped_samples > 0,
            "the sum clipped: {levels:?}"
        );
    }

    const FIXTURE_FRAMES: usize = 480_000; // 10 s at 48 kHz.
    const FIXTURE_PACKET: usize = 512;
    /// SHA-256 of the first 10 s the mic-only bus writes for `fixture_sample`
    /// at +3 dB (512-frame packets, 50 ms playout), captured on macOS. The
    /// fixture uses `f32::sin`, whose last bits differ between platform math
    /// libraries, so the pinned digest is checked on macOS only. Every
    /// platform instead compares the real bus byte for byte with
    /// `reference_writer_bytes`, the chunk-by-chunk writer path the digest
    /// pins.
    ///
    /// Re-pinned by plan 200 A1 (was `ed3f07a9…683fc7`, the pre-S2 writer):
    /// the fold now decides per block with a ~150 ms level detector instead
    /// of per sample. The fixture's 100 ms one-channel-silent stretches are
    /// too short to move the detector 20 dB, so they are now averaged with
    /// the silent channel (half level) instead of switching to the live
    /// channel sample by sample, and samples under 1e-5 are no longer zeroed
    /// (A1 digest `02d599b4…1683c9`).
    ///
    /// Re-pinned again by plan 200 A2: the microphone-only path now runs the
    /// peak limiter. This fixture is not under the ceiling: at +3 dB the
    /// average of its 0.6 and 0.9 tones peaks near 1.06, which the old path
    /// clamped at full scale and the limiter now holds at -1 dBFS. Its quiet
    /// stretches still pass at exact unity once the limiter releases, and
    /// `a_mic_under_the_ceiling_writes_exactly_the_unlimited_bytes` pins the
    /// byte identity of a microphone that stays under the ceiling.
    #[cfg(target_os = "macos")]
    const MIC_ONLY_GOLDEN_SHA256: &str =
        "79dddc3133cecec949aec3960d897a896149f498f2d5728f44da089f8adb57b5";

    /// Deterministic stereo fixture addressed by absolute sample position:
    /// different L/R tones, with one-channel-silent and both-silent stretches
    /// every second, and the +3 dB gain pushing the average past the limiter
    /// ceiling.
    fn fixture_sample(position: usize) -> (f32, f32) {
        let t = position as f32 / 48_000.0;
        let left = 0.6 * (std::f32::consts::TAU * 440.0 * t).sin();
        let right = 0.9 * (std::f32::consts::TAU * 660.0 * t).sin();
        match position % 48_000 {
            4_800..9_600 => (left, 0.0),
            14_400..19_200 => (0.0, right),
            24_000..26_400 => (0.0, 0.0),
            _ => (left, right),
        }
    }

    fn fixture_packet(index: usize, epoch: Instant) -> AudioFrame {
        let first = index * FIXTURE_PACKET;
        let mut samples = Vec::with_capacity(FIXTURE_PACKET * 2);
        for position in first..first + FIXTURE_PACKET {
            let (left, right) = fixture_sample(position);
            samples.push(left);
            samples.push(right);
        }
        AudioFrame {
            timestamp_micros: (first as u64) * 1_000_000 / 48_000,
            captured_within: None,
            captured_at: epoch
                + Duration::from_nanos(((first + FIXTURE_PACKET) as u64) * 1_000_000_000 / 48_000),
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples,
        }
    }

    fn fixture_settings() -> AudioProcessingSettings {
        AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 3.0,
            muted: false,
        }
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    struct StopOnDrop {
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }

    /// Sends pre-built packets in real time: each packet is released once
    /// the wall clock passes its `captured_at` (a real device cannot deliver
    /// a buffer before it ends). The stream stays open after the last packet.
    fn timed_source(
        id: &str,
        packets: Vec<AudioFrame>,
        failure: Option<Arc<std::sync::Mutex<Option<String>>>>,
    ) -> ProducerSource {
        timed_source_observed(id, packets, failure, None, SourceRole::Microphone)
    }

    fn timed_source_observed(
        id: &str,
        packets: Vec<AudioFrame>,
        failure: Option<Arc<std::sync::Mutex<Option<String>>>>,
        observation: Option<Arc<std::sync::Mutex<MixTestObservation>>>,
        role: SourceRole,
    ) -> ProducerSource {
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let fixture = observation.as_ref().and_then(|observation| {
            let observation = observation.lock().unwrap();
            observation
                .fixture_gate
                .clone()
                .map(|gate| (gate, observation.epoch))
        });
        // What is due already waits when the mix begins, as from a device that
        // has been running.
        let mut packets = packets.into_iter().peekable();
        if observation.is_none() {
            let now = Instant::now();
            while let Some(packet) = packets.next_if(|packet| packet.captured_at <= now) {
                sender.send(packet).unwrap();
            }
        }
        let worker = thread::spawn(move || {
            for packet in packets {
                loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    match packet.captured_at.checked_duration_since(Instant::now()) {
                        Some(remaining) => thread::sleep(remaining.min(Duration::from_millis(5))),
                        None => break,
                    }
                }
                let fixture_end = fixture.as_ref().map(|(_, epoch)| {
                    (packet
                        .captured_at
                        .saturating_duration_since(*epoch)
                        .as_secs_f64()
                        * 48_000.0)
                        .round() as u64
                });
                if let Some((gate, _)) = &fixture
                    && !gate
                        .permit_packet(fixture_end.unwrap(), &worker_stop)
                        .unwrap_or(false)
                {
                    return;
                }
                let delivery = observation.as_ref().map(|_| {
                    (
                        packet.captured_at,
                        packet.frame_count() as u64,
                        packet.timestamp_micros,
                    )
                });
                if sender.send(packet).is_err() {
                    return;
                }
                if let Some((end, frames, device_timestamp_us)) = delivery {
                    let sent = Instant::now();
                    let observation = observation.as_ref().unwrap();
                    observation.lock().unwrap().delivered(
                        role,
                        end,
                        frames,
                        device_timestamp_us,
                        sent,
                    );
                }
                if let Some((gate, _)) = &fixture {
                    gate.delivered(role, fixture_end.unwrap());
                }
            }
            while !worker_stop.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
        });
        ProducerSource {
            device_id: id.into(),
            device_name: id.into(),
            receiver,
            stats: Arc::new(AudioCaptureStats::default()),
            _owner: Box::new(StopOnDrop {
                stop,
                thread: Some(worker),
            }),
            failure,
            stderr_tail: None,
            stop_cause: None,
            #[cfg(debug_assertions)]
            caption_injector: None,
        }
    }

    fn spawn_fifo_reader(
        path: PathBuf,
    ) -> (
        thread::JoinHandle<Vec<u8>>,
        tokio::sync::watch::Receiver<usize>,
    ) {
        spawn_fifo_reader_with_stall(path, None, Default::default())
    }

    /// A reader that, once it has read `stall.0` frames, stops draining the
    /// FIFO for `stall.1`: FFmpeg pausing its audio input while its video
    /// input is late (plan 076). `goes_on` ends the pause early. One that
    /// pauses for ever ([`Duration::MAX`]) leaves: FFmpeg with all the sound it
    /// needs.
    fn spawn_fifo_reader_with_stall(
        path: PathBuf,
        mut stall: Option<(usize, Duration)>,
        goes_on: Arc<AtomicBool>,
    ) -> (
        thread::JoinHandle<Vec<u8>>,
        tokio::sync::watch::Receiver<usize>,
    ) {
        use std::io::Read;
        let (progress_tx, progress_rx) = tokio::sync::watch::channel(0_usize);
        let reader = thread::spawn(move || {
            // Opening blocks until the bus connects its writer.
            let mut file = std::fs::File::open(path).unwrap();
            // A blocking read was seen to miss the writer's close on a macOS
            // FIFO (no writer left anywhere, read still parked) and hang the
            // suite. Read non-blocking and treat a long silence as the end:
            // the bus writes a chunk every 10 ms while it runs.
            #[cfg(unix)]
            {
                use std::os::fd::AsRawFd;
                let fd = file.as_raw_fd();
                // SAFETY: fcntl on a descriptor this thread owns.
                unsafe {
                    let flags = libc::fcntl(fd, libc::F_GETFL);
                    assert!(flags >= 0, "F_GETFL failed");
                    assert!(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0);
                }
            }
            const IDLE_END: Duration = Duration::from_secs(10);
            let mut bytes = Vec::new();
            let mut buffer = vec![0_u8; 64 * 1024];
            let mut last_data = Instant::now();
            loop {
                if let Some((after, pause)) = stall
                    && bytes.len() / 8 >= after
                {
                    if pause == Duration::MAX {
                        return bytes;
                    }
                    stall = None;
                    let over = Instant::now() + pause;
                    while !goes_on.load(Ordering::Acquire)
                        && let Some(left) = over.checked_duration_since(Instant::now())
                    {
                        thread::sleep(left.min(Duration::from_millis(5)));
                    }
                    last_data = Instant::now();
                }
                match file.read(&mut buffer) {
                    Ok(0) => return bytes,
                    Ok(count) => {
                        bytes.extend_from_slice(&buffer[..count]);
                        progress_tx.send_replace(bytes.len() / 8);
                        last_data = Instant::now();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if last_data.elapsed() >= IDLE_END {
                            return bytes;
                        }
                        wait_readable(&file);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => panic!("{error}"),
                }
            }
        });
        (reader, progress_rx)
    }

    /// Waits for data (or the writer's close) instead of a fixed sleep, so
    /// the reader drains as fast as a real one on a slow machine too: a
    /// VM stretches a 2 ms sleep into a crawl that looks like a stalled
    /// reader to the bus (plan 076).
    fn wait_readable(file: &std::fs::File) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let mut descriptor = libc::pollfd {
                fd: file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one pollfd for a descriptor this thread owns.
            unsafe {
                libc::poll(&mut descriptor, 1, 20);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// Everything the bus reports until an output stall is (the episode
    /// ends once the bus catches up, which a slow machine takes longer to
    /// do), and the output position at that moment.
    /// Waits for the stall report, or on Linux (plan 257 S1) for the bus to
    /// get past the stall: the backlog rides it out with nothing lost, and a
    /// stall that cost no audio is logged, never reported. `resumed_at` is
    /// the bus frame where the fixture reader resumes.
    async fn observe_until_stall_reported(
        bus: &Bus,
        resumed_at: usize,
    ) -> (
        Vec<SourceLoss>,
        Vec<OutputStallReport>,
        NativeAudioInputState,
        usize,
    ) {
        let (mut losses, mut stalls) = (Vec::new(), Vec::new());
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let observation = bus.session.observation(false);
            losses.extend(observation.losses);
            stalls.extend(observation.output_stalls);
            let settled = cfg!(target_os = "linux") && *bus.progress.borrow() >= resumed_at;
            if !stalls.is_empty() || settled || Instant::now() >= deadline {
                if bus.observation.is_some() {
                    record_mix_boundary(&bus.session, "stall-reported");
                }
                return (
                    losses,
                    stalls,
                    observation.input_state,
                    *bus.progress.borrow(),
                );
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    struct BusRun {
        bytes: Vec<u8>,
        status: AudioBusStatus,
    }

    /// One real bus session fed by the fixture microphone for `frames`
    /// frames. Returns every byte the FIFO reader saw.
    async fn run_fixture_mic_session(frames: usize) -> BusRun {
        let epoch = Instant::now() + Duration::from_millis(300);
        let packets = (0..frames.div_ceil(FIXTURE_PACKET))
            .map(|index| fixture_packet(index, epoch))
            .collect::<Vec<_>>();
        let count = Arc::new(AtomicU64::new(0));
        let producer = prepare_producer_with(
            move || Ok(timed_source("microphone:coreaudio:41", packets, None)),
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            false,
        )
        .await
        .unwrap();
        let path =
            crate::audio::native_audio_fifo_path(&format!("golden-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let (reader, mut progress) = spawn_fifo_reader(path.clone());
        let video_epoch = Arc::new(SessionEpoch::new());
        video_epoch.set(epoch).unwrap();
        let session = attach_prepared(
            Some(InitialAudioSource {
                source: InitialInput::Owned { producer, count },
            }),
            path,
            Some(video_epoch),
            fixture_settings(),
            Duration::from_secs(2),
        );
        tokio::time::timeout(
            Duration::from_secs(30),
            progress.wait_for(|written| *written >= frames),
        )
        .await
        .expect("bus wrote the fixture window")
        .unwrap();
        let status = session.status();
        session.request_stop();
        drop(session);
        BusRun {
            bytes: reader.join().unwrap(),
            status,
        }
    }

    /// Timing can only lose PCM (a packet landing behind the cursor), never
    /// change it. A run with zero discarded/dropped frames is exact.
    fn clean(run: &BusRun) -> bool {
        run.status.counters.discarded_frames == 0 && run.status.counters.dropped_frames == 0
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mic_only_bus_output_matches_the_pre_mixer_golden_bytes() {
        let mut attempts = Vec::new();
        for _ in 0..4 {
            let run = run_fixture_mic_session(FIXTURE_FRAMES).await;
            if clean(&run) {
                assert_matches_reference(&run.bytes);
                return;
            }
            attempts.push(run.status.counters);
        }
        panic!("every attempt lost PCM to scheduling: {attempts:?}");
    }

    /// The fixture pushed through the timeline and `write_chunk_with_clock`,
    /// chunk by chunk, without real time.
    fn reference_writer_bytes() -> Vec<u8> {
        let epoch = Instant::now();
        let mut timeline = AudioTimeline::new();
        timeline.select_generation(0);
        let mut clock: Option<SourceClock> = None;
        let mut next_packet = 0;
        let settings = AudioProcessingSettingsHandle::new(fixture_settings());
        let mut bytes = Vec::with_capacity(FIXTURE_FRAMES * 8);
        let stop = AtomicBool::new(false);
        // Plan 200 A1: one fold across the stream, planned per chunk as the
        // bus does. Plan 200 A2: one limiter across the stream too.
        let mut fold = VoiceFold::default();
        let mut limiter = PeakLimiter::default();
        while timeline.cursor() < FIXTURE_FRAMES as u64 {
            // Deliver every packet that starts within the next 100 ms.
            while next_packet * FIXTURE_PACKET < timeline.cursor() as usize + 4_800 {
                let packet = fixture_packet(next_packet, epoch);
                let clock = clock.get_or_insert_with(|| SourceClock::new(&packet, epoch));
                let (start, frames) = clock.interval(&packet).unwrap();
                assert!(timeline.push(0, start, resample_frame(packet, frames)));
                next_packet += 1;
            }
            let raw = timeline.render_with_provenance();
            let now = Instant::now();
            let write = write_chunk_with_clock(
                &mut bytes,
                &raw.samples,
                &settings,
                fold.plan(&raw.samples, 2),
                limiter,
                &stop,
                &AtomicBool::new(false),
                || now,
                || {},
            )
            .unwrap();
            limiter = write.limiter;
            assert_eq!(write.written.stale_from, None);
        }
        assert_eq!(bytes.len(), FIXTURE_FRAMES * 8);
        bytes
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mic_only_writer_matches_the_pre_mixer_golden_bytes() {
        assert_eq!(
            sha256_hex(&reference_writer_bytes()),
            MIC_ONLY_GOLDEN_SHA256
        );
    }

    /// The real bus output must equal the reference writer bytes exactly.
    fn assert_matches_reference(bytes: &[u8]) {
        let reference = reference_writer_bytes();
        assert_eq!(
            sha256_hex(&bytes[..FIXTURE_FRAMES * 8]),
            sha256_hex(&reference),
            "mic-only bus bytes differ from the reference writer"
        );
    }

    // ---- Plan 069 S2: the mixer ------------------------------------------

    /// The pre-mixer golden with the bus at the system-audio playout delay:
    /// decision 13 changes write timing only, never the PCM bytes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn playout_delay_150ms_writes_the_same_bytes_as_50ms() {
        let mut attempts = Vec::new();
        for _ in 0..4 {
            let run = run_fixture_mic_session_with(
                FIXTURE_FRAMES,
                SessionAudioOptions {
                    playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                    ..SessionAudioOptions::default()
                },
            )
            .await;
            if clean(&run) {
                assert_matches_reference(&run.bytes);
                return;
            }
            attempts.push(run.status.counters);
        }
        panic!("every attempt lost PCM to scheduling: {attempts:?}");
    }

    /// Decision 8 on the real bus: a microphone bus delay of N frames writes
    /// N frames of silence, then exactly the undelayed bytes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn microphone_bus_delay_shifts_the_written_pcm_by_exactly_n_frames() {
        const FRAMES: usize = 96_000;
        const DELAY: usize = 4_837;
        for _ in 0..4 {
            let (base, delayed) = tokio::join!(
                run_fixture_mic_session_with(FRAMES + DELAY, SessionAudioOptions::default()),
                run_fixture_mic_session_with(
                    FRAMES + DELAY,
                    SessionAudioOptions {
                        microphone_delay_frames: DELAY as u64,
                        ..SessionAudioOptions::default()
                    },
                ),
            );
            if !clean(&base) || !clean(&delayed) {
                continue;
            }
            assert!(delayed.bytes[..DELAY * 8].iter().all(|byte| *byte == 0));
            assert_eq!(
                &delayed.bytes[DELAY * 8..(DELAY + FRAMES) * 8],
                &base.bytes[..FRAMES * 8]
            );
            return;
        }
        panic!("every attempt lost PCM to scheduling");
    }

    /// S4: a microphone offset at its +1000 ms ceiling becomes a 48 000-frame
    /// bus delay on a system-audio platform (decision 8). Every delayed packet
    /// then lands a full second plus the playout delay ahead of the cursor, so
    /// the ahead-of-cursor cap widens by the delay or the take records silence.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn microphone_bus_delay_at_the_offset_ceiling_keeps_every_frame() {
        const FRAMES: usize = 24_000;
        const DELAY: usize = 48_000;
        let options = SessionAudioOptions {
            playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
            ..SessionAudioOptions::default()
        };
        let mut attempts = Vec::new();
        for _ in 0..4 {
            let (base, delayed) = tokio::join!(
                run_fixture_mic_session_with(FRAMES + DELAY, options),
                run_fixture_mic_session_with(
                    FRAMES + DELAY,
                    SessionAudioOptions {
                        microphone_delay_frames: DELAY as u64,
                        ..options
                    },
                ),
            );
            if !clean(&base) || !clean(&delayed) {
                attempts.push((base.status.counters, delayed.status.counters));
                continue;
            }
            assert!(delayed.bytes[..DELAY * 8].iter().all(|byte| *byte == 0));
            assert_eq!(
                &delayed.bytes[DELAY * 8..(DELAY + FRAMES) * 8],
                &base.bytes[..FRAMES * 8]
            );
            return;
        }
        panic!("every attempt lost PCM: {attempts:?}");
    }

    async fn run_fixture_mic_session_with(frames: usize, options: SessionAudioOptions) -> BusRun {
        let epoch = Instant::now() + Duration::from_millis(300);
        let packets = (0..frames.div_ceil(FIXTURE_PACKET))
            .map(|index| fixture_packet(index, epoch))
            .collect::<Vec<_>>();
        let bus = start_bus(epoch, Some(packets), fixture_settings(), options).await;
        bus.wait_for_frames(frames).await;
        let status = bus.session.status();
        let (bytes, _) = bus.finish();
        BusRun { bytes, status }
    }

    /// Packets of `packet_frames` covering bus positions
    /// `[first, first + frames)`, stamped like a real device: an arbitrary
    /// device-clock origin and `captured_at` at the END of each packet.
    fn signal_packets(
        epoch: Instant,
        first: usize,
        frames: usize,
        packet_frames: usize,
        sample: impl Fn(usize) -> (f32, f32),
    ) -> Vec<AudioFrame> {
        let mut packets = Vec::new();
        let mut start = first;
        while start < first + frames {
            let count = packet_frames.min(first + frames - start);
            let mut samples = Vec::with_capacity(count * 2);
            for position in start..start + count {
                let (left, right) = sample(position);
                samples.push(left);
                samples.push(right);
            }
            packets.push(AudioFrame {
                timestamp_micros: 7_000_000_000 + (start as u64) * 1_000_000 / 48_000,
                captured_within: None,
                captured_at: epoch
                    + Duration::from_nanos(((start + count) as u64) * 1_000_000_000 / 48_000),
                sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
                channels: NATIVE_AUDIO_CHANNELS,
                samples,
            });
            start += count;
        }
        packets
    }

    /// A position-addressed stereo system signal below the limiter ceiling,
    /// so an aligned sample can be checked for exact equality.
    fn system_signal(position: usize) -> (f32, f32) {
        let phase = (position % 997) as f32 / 997.0;
        (0.1 + 0.6 * phase, -0.05 - 0.3 * phase)
    }

    struct Bus {
        session: SessionAudio,
        reader: thread::JoinHandle<Vec<u8>>,
        progress: tokio::sync::watch::Receiver<usize>,
        /// Ends the reader's pause early.
        reader_goes_on: Arc<AtomicBool>,
        observation: Option<Arc<std::sync::Mutex<MixTestObservation>>>,
    }
    impl Bus {
        async fn wait_for_frames(&self, frames: usize) {
            let mut progress = self.progress.clone();
            tokio::time::timeout(
                Duration::from_secs(30),
                progress.wait_for(|written| *written >= frames),
            )
            .await
            .expect("bus output progressed")
            .unwrap();
            if self.observation.is_some() {
                record_mix_boundary(&self.session, "reader-ack");
            }
        }
        fn finish(self) -> (Vec<u8>, AudioBusStatus) {
            let status = self.session.status();
            self.session.request_stop();
            drop(self.session);
            (self.reader.join().unwrap(), status)
        }
    }

    async fn start_bus(
        epoch: Instant,
        microphone: Option<Vec<AudioFrame>>,
        settings: AudioProcessingSettings,
        options: SessionAudioOptions,
    ) -> Bus {
        start_bus_with_stall(epoch, microphone, settings, options, None).await
    }

    async fn start_bus_with_stall(
        epoch: Instant,
        microphone: Option<Vec<AudioFrame>>,
        settings: AudioProcessingSettings,
        options: SessionAudioOptions,
        reader_stall: Option<(usize, Duration)>,
    ) -> Bus {
        start_bus_observed(epoch, microphone, settings, options, reader_stall, None).await
    }

    async fn start_observed_bus(
        epoch: Instant,
        microphone: Option<Vec<AudioFrame>>,
        settings: AudioProcessingSettings,
        options: SessionAudioOptions,
        reader_stall: Option<(usize, Duration)>,
    ) -> (Bus, Arc<std::sync::Mutex<MixTestObservation>>) {
        start_observed_bus_with_trace(epoch, microphone, settings, options, reader_stall, None)
            .await
    }

    async fn start_observed_bus_with_trace(
        epoch: Instant,
        microphone: Option<Vec<AudioFrame>>,
        settings: AudioProcessingSettings,
        options: SessionAudioOptions,
        reader_stall: Option<(usize, Duration)>,
        trace_window: Option<(u64, u64)>,
    ) -> (Bus, Arc<std::sync::Mutex<MixTestObservation>>) {
        let mut observation = MixTestObservation::new(epoch, options.playout_delay);
        observation.trace = trace_window.map(|(from, to)| MixWindowTrace::new(from, to));
        let observation = Arc::new(std::sync::Mutex::new(observation));
        let bus = start_bus_observed(
            epoch,
            microphone,
            settings,
            options,
            reader_stall,
            Some(observation.clone()),
        )
        .await;
        (bus, observation)
    }

    /// The mix, with its microphone, that has yet to be told `video_epoch`.
    async fn start_bus_untold(video_epoch: Arc<SessionEpoch>, microphone: Vec<AudioFrame>) -> Bus {
        let count = Arc::new(AtomicU64::new(0));
        let producer = prepare_producer_with(
            move || Ok(timed_source("microphone:coreaudio:41", microphone, None)),
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            false,
        )
        .await
        .unwrap();
        let path =
            crate::audio::native_audio_fifo_path(&format!("mix-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let (reader, progress) =
            spawn_fifo_reader_with_stall(path.clone(), None, Default::default());
        let session = attach_prepared_with(
            Some(InitialAudioSource {
                source: InitialInput::Owned { producer, count },
            }),
            path,
            Some(video_epoch),
            AudioProcessingSettings::default(),
            crate::audio::NATIVE_AUDIO_SOURCE_STALL_TIMEOUT,
            SessionAudioOptions {
                echo_guard: false,
                ..system_options()
            },
        );
        Bus {
            session,
            reader,
            progress,
            reader_goes_on: Default::default(),
            observation: None,
        }
    }

    async fn start_bus_observed(
        epoch: Instant,
        microphone: Option<Vec<AudioFrame>>,
        settings: AudioProcessingSettings,
        options: SessionAudioOptions,
        reader_stall: Option<(usize, Duration)>,
        observation: Option<Arc<std::sync::Mutex<MixTestObservation>>>,
    ) -> Bus {
        let source = match microphone {
            Some(packets) => {
                let count = Arc::new(AtomicU64::new(0));
                let source_observation = observation.clone();
                let producer = prepare_producer_with(
                    move || {
                        Ok(timed_source_observed(
                            "microphone:coreaudio:41",
                            packets,
                            None,
                            source_observation,
                            SourceRole::Microphone,
                        ))
                    },
                    Arc::new(AtomicBool::new(false)),
                    count.clone(),
                    spawn_owner,
                    |_| {},
                    false,
                )
                .await
                .unwrap();
                Some(InitialAudioSource {
                    source: InitialInput::Owned { producer, count },
                })
            }
            None => None,
        };
        let path =
            crate::audio::native_audio_fifo_path(&format!("mix-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let reader_goes_on = Arc::new(AtomicBool::new(false));
        let (reader, progress) =
            spawn_fifo_reader_with_stall(path.clone(), reader_stall, reader_goes_on.clone());
        let fixture_gate = observation
            .as_ref()
            .and_then(|observation| observation.lock().unwrap().fixture_gate.clone());
        let video_epoch = Arc::new(SessionEpoch::new());
        if fixture_gate.is_none() {
            video_epoch.set(epoch).unwrap();
        }
        let session = attach_prepared_with(
            source,
            path,
            Some(video_epoch.clone()),
            settings,
            crate::audio::NATIVE_AUDIO_SOURCE_STALL_TIMEOUT,
            options,
        );
        if let Some(observation) = &observation {
            observation.lock().unwrap().reader = Some(progress.clone());
            session.handle.shared.lock().unwrap().mix_observation = Some(observation.clone());
        }
        if let Some(gate) = fixture_gate {
            session.handle.shared.lock().unwrap().mix_fixture_gate = Some(gate.clone());
            video_epoch.set(epoch).unwrap();
        }
        Bus {
            session,
            reader,
            progress,
            reader_goes_on,
            observation,
        }
    }

    async fn prepare_system(
        handle: &SystemAudioHandle,
        packets: Vec<AudioFrame>,
        failure: ProducerFailure,
    ) -> SystemAudioProducer {
        let observation = handle.shared.lock().unwrap().mix_observation.clone();
        handle
            .prepare(
                move || {
                    let source = timed_source_observed(
                        "system-audio:default",
                        packets,
                        None,
                        observation,
                        SourceRole::System,
                    );
                    let ProducerSource {
                        receiver,
                        stats,
                        _owner,
                        ..
                    } = source;
                    Ok(ProducerSource::system(
                        "system-audio:default".into(),
                        "System audio".into(),
                        receiver,
                        stats,
                        failure,
                        _owner,
                    ))
                },
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap()
    }

    fn decode(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()))
            .collect()
    }

    fn system_options() -> SessionAudioOptions {
        SessionAudioOptions {
            playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
            system_gain_db: 0.0,
            ..SessionAudioOptions::default()
        }
    }

    async fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
    }

    fn quiet_failure() -> ProducerFailure {
        Arc::new(std::sync::Mutex::new(None))
    }

    /// Frames in `from..to` whose left sample is exactly `value`.
    /// The stall fixtures pause the reader at 72 000 frames for 3 s.
    const STALL_AT: usize = 72_000;
    const STALL_RESUMES_AT: usize = STALL_AT + 48_000 * 3;

    fn frames_at(samples: &[f32], from: usize, to: usize, value: f32) -> usize {
        (from..to.min(samples.len() / 2))
            .filter(|frame| samples[frame * 2] == value)
            .count()
    }

    /// The fixture microphone (left sample `value`) fills `from..to`, except
    /// the frames the bus wrote as silence because the FIFO held a chunk for
    /// longer than it is kept (`stale_written`, plan 076: an output stall, never
    /// a source loss). A busy host that starves the fixture reader can hold a write
    /// anywhere, not only in the staged stall (a macOS runner wrote 64 frames
    /// of a chunk and silenced the other 416). Every other frame must still
    /// be the microphone, and at most two chunks (the Linux branch's
    /// tolerance for the stalled stretch) may be silenced this way. A retired
    /// microphone gives generated silence, never stale-written frames, so it
    /// still fails here.
    fn assert_microphone_window(
        samples: &[f32],
        from: usize,
        to: usize,
        value: f32,
        stale_written: u64,
        what: &str,
    ) {
        let frames = to - from;
        let heard = frames_at(samples, from, to, value);
        let held = usize::try_from(stale_written).unwrap();
        assert_eq!(
            heard + held,
            frames,
            "{what}: {heard} microphone frames and {held} written as silence for a held \
             output, of {frames}"
        );
        assert!(
            held <= 2 * CHUNK_FRAMES,
            "{what}: {held} frames written as silence for a held output, more than two chunks"
        );
    }

    fn record_mix_boundary(session: &SessionAudio, name: &'static str) {
        let shared = session.handle.shared.lock().unwrap();
        if let Some(observation) = &shared.mix_observation {
            observation.lock().unwrap().boundary(name, &shared);
        }
    }

    fn set_mix_window(evidence: &Arc<std::sync::Mutex<MixTestObservation>>, from: u64, to: u64) {
        evidence.lock().unwrap().window = Some((from, to));
    }

    // This classification is evidence, never an acceptance predicate. Each
    // existing assertion below still inspects its original samples/tolerance.
    // Report only after the actual bus/reader cleanup; no PCM is retained here.
    fn report_mix_evidence(
        case: &'static str,
        evidence: &Arc<std::sync::Mutex<MixTestObservation>>,
        samples: &[f32],
        expected: (f32, f32),
        tolerance: f32,
    ) {
        let evidence = evidence.lock().unwrap();
        let histogram = evidence.window.map(|(from, to)| {
            let available = samples.len() as u64 / 2;
            let lane = |channel: usize, expected: f32| {
                let (mut zero, mut matching, mut altered_nonzero) = (0_u64, 0_u64, 0_u64);
                for frame in from.min(available)..to.min(available) {
                    let sample = samples[frame as usize * 2 + channel];
                    if sample == 0.0 {
                        zero += 1;
                    } else if (sample - expected).abs() <= tolerance {
                        matching += 1;
                    } else {
                        altered_nonzero += 1;
                    }
                }
                serde_json::json!({"zero": zero, "expected": matching, "alteredNonzero": altered_nonzero})
            };
            serde_json::json!({
                "from": from, "to": to, "availableFrames": available,
                "missingFrames": (to - from).saturating_sub(to.min(available).saturating_sub(from.min(available))),
                "expectedLeft": expected.0, "expectedRight": expected.1, "classificationTolerance": tolerance,
                "left": lane(0, expected.0), "right": lane(1, expected.1)
            })
        });
        eprintln!(
            "mix-observation: {}",
            serde_json::json!({
                "case": case, "observation": evidence.value(), "inspectedWindow": histogram,
                "windowTrace": evidence.trace.as_ref().map(|trace| trace.value(samples))
            })
        );
    }

    /// Plan 076, the owner's stream 1: FFmpeg stopped draining the audio
    /// FIFO for about 3 s (its audio input paused while video was late). The
    /// microphone kept delivering, so it is never retired: the stretch the
    /// reader missed is silent, the microphone is back as soon as the reader
    /// is, and the gap is reported as an output stall, not a source loss.
    /// On 0.9.121 this retired the microphone for the rest of the session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_output_stall_never_retires_a_healthy_microphone() {
        for options in [SessionAudioOptions::default(), system_options()] {
            let epoch = Instant::now() + Duration::from_millis(100);
            let microphone = signal_packets(epoch, 0, 48_000 * 30, 480, |_| (0.2, 0.2));
            // The trace covers the "before" window, so a write the host held
            // there is read from the bus's own accounting.
            let (bus, evidence) = start_observed_bus_with_trace(
                epoch,
                Some(microphone),
                AudioProcessingSettings::default(),
                options,
                Some((72_000, Duration::from_secs(3))),
                Some((24_000, STALL_AT as u64)),
            )
            .await;
            let (losses, stalls, input_state, caught_up) =
                observe_until_stall_reported(&bus, STALL_RESUMES_AT).await;
            set_mix_window(
                &evidence,
                (caught_up + 48_000) as u64,
                (caught_up + 96_000) as u64,
            );
            // One second of output after the bus caught up.
            bus.wait_for_frames(caught_up + 48_000 * 2).await;
            assert!(bus.session.microphone_owner_present(), "never retired");
            let (bytes, _) = bus.finish();
            let samples = decode(&bytes);
            report_mix_evidence(
                "microphone-after-stall",
                &evidence,
                &samples,
                (0.2, 0.2),
                0.0,
            );
            let (held_before, held_after) = {
                let evidence = evidence.lock().unwrap();
                let traced = evidence.trace.as_ref().unwrap().stale_written_frames();
                (
                    traced.expect("every write before the stall was traced"),
                    evidence.window_stale_frames,
                )
            };
            assert_eq!(losses, vec![], "not a source loss");
            assert_eq!(input_state, NativeAudioInputState::Live);
            if cfg!(target_os = "linux") {
                // Plan 257 S1 (Linux): the backlog keeps the stalled stretch;
                // only the chunk blocked when the reader stopped can lose its
                // stale tail, and nothing audible is reported.
                assert_eq!(stalls, vec![], "nothing was lost to report");
                let kept = frames_at(&samples, STALL_AT, STALL_RESUMES_AT, 0.2);
                assert!(
                    kept >= STALL_RESUMES_AT - STALL_AT - 2 * CHUNK_FRAMES,
                    "the stalled stretch keeps the microphone: {kept}"
                );
            } else {
                // Scheduling jitter may split the episode; together they
                // cover the stall.
                assert!(!stalls.is_empty(), "the stall is reported");
                let longest = stalls.iter().map(|stall| stall.duration_ms).max().unwrap();
                assert!(longest >= 2_500, "{stalls:?}");
                let lost: u64 = stalls.iter().map(|stall| stall.lost_ms).sum();
                assert!(lost >= 1_000, "{stalls:?}");
            }
            assert_microphone_window(&samples, 24_000, STALL_AT, 0.2, held_before, "before");
            assert_microphone_window(
                &samples,
                caught_up + 48_000,
                caught_up + 96_000,
                0.2,
                held_after,
                "the microphone is back after the stall",
            );
        }
    }

    /// #3632: a sleep too long to keep is cut from the picture, so the sound
    /// goes on right where it stopped instead of a whole sleep later.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sleep_that_is_cut_leaves_no_silence_in_the_sound() {
        const PAUSE_AT: usize = 96_000;
        const PAUSE: usize = 48_000 * 5 / 2;
        let epoch = Instant::now() + Duration::from_millis(100);
        let mut microphone = signal_packets(epoch, 0, PAUSE_AT, 480, |_| (0.2, 0.2));
        microphone.extend(signal_packets(
            epoch,
            PAUSE_AT + PAUSE,
            48_000 * 6,
            480,
            |_| (0.2, 0.2),
        ));
        let take = Arc::new(SessionEpoch::cutting_after(Duration::from_secs(2)));
        take.join_picture();
        take.set(epoch).unwrap();
        let bus = start_bus_untold(take.clone(), microphone).await;
        bus.session.handle.shared.lock().unwrap().bus_pause_fixture =
            Some((PAUSE_AT as u64, Duration::from_millis(2_500)));
        // A sound pressed after the sleep, before the bus runs again: it waits
        // while the bus sleeps.
        while *bus.progress.borrow() < PAUSE_AT - 4_800 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        let pressed = Duration::from_secs(7);
        let (acknowledgement, placed) = tokio::sync::oneshot::channel();
        bus.session
            .soundboard()
            .commands
            .try_send(SoundCommand::Start {
                voice: SoundVoiceStart {
                    key: 1,
                    pcm: vec![0; 960].into(),
                    gain: 1.0,
                    looping: false,
                },
                received_at: epoch + pressed,
                acknowledgement,
            })
            .ok()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while *bus.progress.borrow() < PAUSE_AT + 96_000 {
            assert!(Instant::now() < deadline, "the bus got past the sleep");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let cut = take.cut(0).expect("the sleep is cut");
        assert_eq!(take.cut(1), None);
        assert!(cut >= Duration::from_millis(2_500), "{cut:?}");
        let sample = ((pressed - cut).as_nanos() * 48_000 / 1_000_000_000) as u64;
        assert_eq!(
            placed.await.unwrap(),
            SoundPlacement::OnAir {
                sample,
                late: false
            },
            "the sound lands where it was pressed, without the sleep"
        );
        let observation = bus.session.observation(false);
        assert_eq!(observation.losses, vec![], "the microphone was not lost");
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        let tolerance = 2 * CHUNK_FRAMES;
        let before = frames_at(&samples, 24_000, PAUSE_AT - 24_000, 0.2);
        assert!(before >= PAUSE_AT - 48_000 - tolerance, "before: {before}");
        // A pause that overshoots on a slow runner only loses what the
        // microphone would have captured meanwhile.
        let late = (cut.as_millis() as usize - 2_500) * 48;
        let after = frames_at(&samples, PAUSE_AT + 24_000, PAUSE_AT + 72_000, 0.2);
        assert!(
            after + late >= 48_000 - tolerance,
            "after: {after}, {late} late"
        );
    }

    /// Issue #3214: this computer stopped the whole backend for 2.5 s. The
    /// microphone never stopped, so it is never retired: the stretch is
    /// reported as an output stall the bus did not run through, and the
    /// microphone is back right after it. Before, the bus counted its own
    /// pause against the microphone and retired it, and the session reopened
    /// it (in the dev app that cost another second of audio). Two shapes:
    /// - its next buffers already wait when the bus runs again (a capture
    ///   worker process kept running): before, "none could be placed";
    /// - nothing waits, since the capture thread stopped with the bus (an
    ///   in-process capture): before, "the capture stopped".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paused_backend_keeps_its_microphone() {
        const PAUSE_AT: usize = 72_000;
        const PAUSE_MS: u64 = 2_500;
        const CAUGHT_UP_MS: u64 = OUTPUT_CAUGHT_UP_FRAMES * 1_000 / 48_000;
        for hole in [120_000, 120_000 + 14_400] {
            let resumes_at = PAUSE_AT + hole;
            let epoch = Instant::now() + Duration::from_millis(100);
            let mut microphone = signal_packets(epoch, 0, PAUSE_AT, 480, |_| (0.2, 0.2));
            microphone.extend(signal_packets(epoch, resumes_at, 48_000 * 10, 480, |_| {
                (0.2, 0.2)
            }));
            let bus = start_bus(
                epoch,
                Some(microphone),
                AudioProcessingSettings::default(),
                SessionAudioOptions::default(),
            )
            .await;
            bus.session.handle.shared.lock().unwrap().bus_pause_fixture =
                Some((PAUSE_AT as u64, Duration::from_millis(PAUSE_MS)));
            let (mut losses, mut recoveries, mut stalls) = (Vec::new(), Vec::new(), Vec::new());
            let observe = |losses: &mut Vec<SourceLoss>,
                           recoveries: &mut Vec<SourceRecovery>,
                           stalls: &mut Vec<OutputStallReport>| {
                let observation = bus.session.observation(false);
                losses.extend(observation.losses);
                recoveries.extend(observation.recoveries);
                stalls.extend(observation.output_stalls);
                observation.input_state
            };
            // Wait for the pause stall report first, then a second of live
            // output past both the microphone's hole and the stall episode.
            let deadline = Instant::now() + Duration::from_secs(20);
            let pause_stall = loop {
                observe(&mut losses, &mut recoveries, &mut stalls);
                if let Some(stall) = stalls
                    .iter()
                    .find(|stall| stall.unwatched_ms >= PAUSE_MS)
                    .cloned()
                {
                    break stall;
                }
                assert!(
                    Instant::now() < deadline,
                    "the pause stall was reported ({hole}): {stalls:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            let episode_end = PAUSE_AT + pause_stall.duration_ms as usize * 48;
            let back_at = resumes_at.max(episode_end);
            while *bus.progress.borrow() < back_at + 48_000 {
                observe(&mut losses, &mut recoveries, &mut stalls);
                assert!(Instant::now() < deadline, "the bus got past the pause");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let input_state = observe(&mut losses, &mut recoveries, &mut stalls);
            assert!(bus.session.microphone_owner_present(), "never retired");
            let (bytes, _) = bus.finish();
            let samples = decode(&bytes);
            assert_eq!(losses, vec![], "not a source loss ({hole})");
            assert_eq!(recoveries, vec![], "not a timeline loss either ({hole})");
            assert_eq!(input_state, NativeAudioInputState::Live);
            assert!(
                pause_stall.mostly_unwatched(),
                "classified as a bus pause, not a reader stall ({hole}): {pause_stall:?}"
            );
            // The episode ends once the cursor catches up within
            // OUTPUT_CAUGHT_UP_FRAMES (100 ms) of the wall clock. Under
            // OutputStall::finish, lost_ms counts captured frames dropped while
            // behind plus silence written during the pause (capped at
            // unwatched_ms), so if thread::sleep(2.5 s) overshoots on a slow
            // runner, lost_ms scales with the actual unwatched pause and stays
            // bounded by the episode's own duration.
            let hole_ms = (hole as u64) * 1_000 / 48_000;
            let min_lost_ms = hole_ms
                .min(pause_stall.unwatched_ms)
                .saturating_sub(CAUGHT_UP_MS + 100);
            assert!(
                (min_lost_ms..=pause_stall.duration_ms).contains(&pause_stall.lost_ms),
                "the pause is reported as silent within its episode bounds ({min_lost_ms}..={}, hole={hole}): {pause_stall:?}",
                pause_stall.duration_ms
            );
            let tolerance = 2 * CHUNK_FRAMES;
            let before = frames_at(&samples, 24_000, PAUSE_AT, 0.2);
            assert!(before >= PAUSE_AT - 24_000 - tolerance, "before: {before}");
            let silent = frames_at(&samples, PAUSE_AT + CHUNK_FRAMES, resumes_at, 0.0);
            assert!(
                silent >= resumes_at - PAUSE_AT - CHUNK_FRAMES - tolerance,
                "the pause is silent: {silent}"
            );
            let after = frames_at(&samples, back_at + 24_000, back_at + 48_000, 0.2);
            assert!(
                after >= 24_000 - tolerance,
                "the microphone is back: {after}"
            );
        }
    }

    /// W424: this computer stops the whole backend for 2.5 s, and that much
    /// sound is missing. A muted microphone misses none of it, and one that is
    /// unmuted meanwhile misses only what came after.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pause_costs_a_microphone_only_what_it_was_not_muted_for() {
        const PAUSE_AT: usize = 72_000;
        const BACK: usize = PAUSE_AT + 120_000;
        // 400 ms.
        const TOLERANCE: usize = 19_200;
        for (muted, unmutes) in [(false, false), (true, false), (true, true)] {
            let epoch = Instant::now() + Duration::from_millis(100);
            let mut microphone = signal_packets(epoch, 0, PAUSE_AT, 480, |_| (0.2, 0.2));
            microphone.extend(signal_packets(epoch, BACK, 480_000, 480, |_| (0.2, 0.2)));
            let settings = |muted| AudioProcessingSettings {
                muted,
                ..AudioProcessingSettings::default()
            };
            let options = SessionAudioOptions::default();
            let bus = start_bus(epoch, Some(microphone), settings(muted), options).await;
            bus.session.handle.shared.lock().unwrap().bus_pause_fixture =
                Some((PAUSE_AT as u64, Duration::from_millis(2_500)));
            let heard_from = if unmutes {
                bus.wait_for_frames(PAUSE_AT).await;
                tokio::time::sleep(Duration::from_millis(900)).await;
                bus.session.update_processing_settings(settings(false));
                sample_at(epoch, Instant::now())
            } else {
                PAUSE_AT
            };
            bus.wait_for_frames(BACK + 48_000).await;
            let shared = bus.session.handle.shared.clone();
            let missing = shared.lock().unwrap().missing_sound.frames as usize;
            bus.finish();
            if muted && !unmutes {
                assert_eq!(missing, 0, "it was silent anyway");
                continue;
            }
            let expected = BACK.saturating_sub(heard_from);
            assert!(
                missing.abs_diff(expected) < TOLERANCE,
                "{missing} missing, {expected} expected, unmuted at {heard_from}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rnnoise_capture_health_stays_raw_while_output_is_suppressed() {
        use crate::protocol::MicrophoneNoiseSuppression;
        for (mode, gain_db, muted, amplitude) in [
            (MicrophoneNoiseSuppression::Rnnoise, 0.0, false, 0.001),
            (MicrophoneNoiseSuppression::Off, -24.0, false, 0.001),
            (MicrophoneNoiseSuppression::Off, 0.0, true, 0.001),
            (MicrophoneNoiseSuppression::Rnnoise, 0.0, false, 0.0),
        ] {
            let epoch = Instant::now() + Duration::from_millis(100);
            // A second past the observation, so a gated render never waits
            // for a packet the fixture does not have.
            let packets = signal_packets(epoch, 0, 96_000, 480, |position| {
                let sample =
                    amplitude * (std::f32::consts::TAU * 1000.0 * position as f32 / 48_000.0).sin();
                (sample, sample)
            });
            let settings = AudioProcessingSettings {
                gain_db,
                muted,
                noise_suppression: mode,
            };
            let bus = if amplitude == 0.0 {
                start_bus(epoch, Some(packets), settings, system_options()).await
            } else {
                // RNNoise reads two 10 ms frames past the chunk it renders. A
                // fixture thread that sends both late hands the model
                // zero-filled input, and after that silence it passes the
                // tone's return at about unity gain, which this meter reads
                // as 0.001. Render waits for the lookahead instead.
                let options = SessionAudioOptions::default();
                let mut observation = MixTestObservation::new(epoch, options.playout_delay);
                observation.fixture_gate =
                    Some(Arc::new(MixFixtureGate::microphone_with_denoise_lookahead()));
                start_bus_observed(
                    epoch,
                    Some(packets),
                    settings,
                    options,
                    None,
                    Some(Arc::new(std::sync::Mutex::new(observation))),
                )
                .await
            };
            if amplitude == 0.0 {
                let system = bus.session.system_audio();
                let producer = prepare_system(
                    &system,
                    signal_packets(epoch, 0, 48_000, 960, |_| (0.2, -0.2)),
                    quiet_failure(),
                )
                .await;
                bus.session.attach_system(producer).await.unwrap();
            }
            bus.wait_for_frames(36_000).await;
            let live = bus.session.observation(false);
            let finalizing = bus.session.observation(true);
            let (bytes, _) = bus.finish();
            assert!(live.received_capture_frames >= 36_000, "{live:?}");
            assert_eq!(live.capture_session_peak, amplitude, "{live:?}");
            assert_eq!(finalizing.capture_session_peak, amplitude, "{finalizing:?}");
            assert!(finalizing.received_capture_frames >= live.received_capture_frames);
            assert!(
                live.session_peak < 0.001,
                "mode={mode:?}: processed meter remains quiet: {live:?}"
            );
            // Match the observation window. Stop drains later model output,
            // which is not part of the health snapshot asserted above.
            let samples = decode(&bytes);
            let output_peak = samples[..36_000 * 2]
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
            if amplitude == 0.0 {
                assert!(output_peak > 0.1, "system audio must be present");
            } else {
                assert!(output_peak < 0.001, "mode={mode:?}, peak={output_peak}");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rnnoise_paced_stall_recovers_microphone_and_system_without_old_history() {
        for mixed in [false, true] {
            let epoch = Instant::now() + Duration::from_millis(100);
            let voice = crate::echo_guard::fixtures::speech(15.0, 17, 0.4);
            let microphone = signal_packets(epoch, 0, 48_000 * 15, 480, |i| (voice[i], voice[i]));
            let (bus, _) = start_observed_bus(
                epoch,
                Some(microphone),
                AudioProcessingSettings {
                    noise_suppression: crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
                    ..Default::default()
                },
                if mixed {
                    system_options()
                } else {
                    SessionAudioOptions::default()
                },
                Some((72_000, Duration::from_secs(3))),
            )
            .await;
            let system = bus.session.system_audio();
            if mixed {
                let producer = prepare_system(
                    &system,
                    signal_packets(epoch, 0, 48_000 * 15, 960, |_| (0.1, -0.1)),
                    quiet_failure(),
                )
                .await;
                bus.session.attach_system(producer).await.unwrap();
            }
            let (losses, stalls, state, caught_up) =
                observe_until_stall_reported(&bus, STALL_RESUMES_AT).await;
            bus.wait_for_frames(caught_up + 96_000).await;
            assert!(bus.session.microphone_owner_present());
            if mixed {
                assert!(system.observation().attached);
                assert_eq!(system.claim_loss(), None);
            }
            let (bytes, status) = bus.finish();
            let samples = decode(&bytes);
            assert!(losses.is_empty());
            assert_eq!(state, NativeAudioInputState::Live);
            if cfg!(target_os = "linux") {
                // Plan 257 S1 (Linux): the backlog plays the stalled stretch.
                assert_eq!(stalls, vec![]);
            } else {
                assert!(!stalls.is_empty());
                assert!(
                    status.counters.generated_frames > 4800,
                    "stale output becomes generated silence"
                );
            }
            // RNNoise strongly attenuates this synthetic voice. Require real
            // output above float cancellation residue, not a quality score.
            let before_peak = samples[..72_000 * 2]
                .chunks_exact(2)
                .map(|frame| ((frame[0] + frame[1]) * 0.5).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                before_peak > 1e-5,
                "processed microphone is audible before stall: {before_peak}"
            );
            let recovered = &samples[(caught_up + 48_000) * 2..(caught_up + 96_000) * 2];
            let microphone_peak = recovered
                .chunks_exact(2)
                .map(|frame| ((frame[0] + frame[1]) * 0.5).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                microphone_peak > 1e-5,
                "fresh processed microphone recovers: {microphone_peak}"
            );
            for frame in recovered.chunks_exact(2) {
                let expected_difference = if mixed { 0.2 } else { 0.0 };
                assert!(
                    (frame[0] - frame[1] - expected_difference).abs() < 1e-5,
                    "system stereo contribution survives recovery"
                );
            }
        }
    }

    /// Frames noise reduction refuses (65.0, past the +36 dBFS headroom)
    /// while it is On: the bus keeps running, system audio keeps flowing,
    /// the microphone is exact zeros over that stretch and not counted as
    /// captured, nothing non-finite is written, the model recovers, and one
    /// event reports each episode (a refusal within a second of the last
    /// is the same episode).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rnnoise_refused_frames_silence_the_microphone_and_keep_the_bus_running() {
        const FIRST: usize = 48_000;
        const SECOND: usize = 120_000;
        const THIRD: usize = 134_400;
        const BURST: usize = 4_800;
        let bad = |position: usize| {
            (FIRST..FIRST + BURST).contains(&position)
                || (SECOND..SECOND + BURST).contains(&position)
                || (THIRD..THIRD + BURST).contains(&position)
        };
        let epoch = Instant::now() + Duration::from_millis(100);
        let voice = crate::echo_guard::fixtures::speech(4.0, 17, 0.4);
        let microphone = signal_packets(epoch, 0, 48_000 * 4, 480, |i| {
            if bad(i) {
                (65.0, 65.0)
            } else {
                (voice[i], voice[i])
            }
        });
        let bus = start_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings {
                noise_suppression: crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
                ..Default::default()
            },
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        system.set_echo_guard(false);
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 48_000 * 4, 960, |_| (0.1, -0.1)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        bus.wait_for_frames(THIRD + BURST + 24_000).await;
        let live = bus.session.observation(false);
        assert!(
            system.observation().attached,
            "system audio stays in the mix"
        );
        assert!(bus.session.microphone_owner_present());
        let (bytes, status) = bus.finish();
        let samples = decode(&bytes);
        assert_eq!(live.input_state, NativeAudioInputState::Live);
        assert_eq!(
            live.denoise_events.len(),
            2,
            "one event per episode: {:?}",
            live.denoise_events
        );
        assert!(
            live.denoise_events
                .iter()
                .all(|event| event.reason.contains("non-finite or exceeds")),
            "{:?}",
            live.denoise_events
        );
        assert!(live.denoise_events[0].after_ms < live.denoise_events[1].after_ms);
        assert!(
            samples.iter().all(|sample| sample.is_finite()),
            "nothing non-finite is written"
        );
        assert!(
            status.counters.discarded_frames >= BURST as u64,
            "silenced frames are not counted as captured: {:?}",
            status.counters
        );
        let microphone = |frame: &[f32]| (frame[0] + frame[1]) * 0.5;
        let peak_between = |from: usize, to: usize| {
            samples[from * 2..to * 2]
                .chunks_exact(2)
                .map(|frame| microphone(frame).abs())
                .fold(0.0_f32, f32::max)
        };
        // RNNoise strongly attenuates this synthetic voice. Require real
        // output above float cancellation residue, not a quality score.
        let before = peak_between(24_000, FIRST - 960);
        assert!(
            before > 1e-5,
            "processed microphone before the fault: {before}"
        );
        // The silenced stretch: the bad hops plus the two chunks whose
        // lookahead held the first of them. The microphone is exact zeros
        // and the system stereo signal is written unchanged beside it.
        for (from, to) in [
            (FIRST - 960, FIRST + BURST),
            (SECOND - 960, SECOND + BURST),
            (THIRD - 960, THIRD + BURST),
        ] {
            for (index, frame) in samples[from * 2..to * 2].chunks_exact(2).enumerate() {
                assert!(
                    microphone(frame).abs() < 1e-6,
                    "microphone is silenced at {}: {frame:?}",
                    from + index
                );
                assert!(
                    (frame[0] - frame[1] - 0.2).abs() < 1e-5,
                    "system audio keeps flowing at {}: {frame:?}",
                    from + index
                );
            }
        }
        let recovered = peak_between(FIRST + BURST + 24_000, SECOND - 960);
        assert!(
            recovered > 1e-5,
            "fresh processed microphone recovers: {recovered}"
        );
    }

    /// The same stall with system audio mixed: neither source is lost, and
    /// both are back after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_output_stall_keeps_system_audio_in_the_mix() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 48_000 * 30, 480, |_| (0.2, 0.2));
        let (bus, evidence) = start_observed_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
            Some((72_000, Duration::from_secs(3))),
        )
        .await;
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 48_000 * 30, 960, |_| (0.5, 0.25)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        let (losses, stalls, _, caught_up) =
            observe_until_stall_reported(&bus, STALL_RESUMES_AT).await;
        set_mix_window(
            &evidence,
            (caught_up + 48_000) as u64,
            (caught_up + 96_000) as u64,
        );
        bus.wait_for_frames(caught_up + 48_000 * 2).await;
        assert!(system.observation().attached, "still in the mix");
        assert_eq!(system.claim_loss(), None, "no system loss");
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        report_mix_evidence("system-after-stall", &evidence, &samples, (0.7, 0.45), 0.0);
        assert_eq!(losses, vec![]);
        if cfg!(target_os = "linux") {
            // Plan 257 S1 (Linux): both sources play through the stall.
            assert_eq!(stalls, vec![], "nothing was lost to report");
            let kept = frames_at(&samples, STALL_AT, STALL_RESUMES_AT, 0.7);
            assert!(
                kept >= STALL_RESUMES_AT - STALL_AT - 2 * CHUNK_FRAMES,
                "the stalled stretch keeps microphone plus system: {kept}"
            );
        } else {
            assert!(!stalls.is_empty(), "the stall is reported");
        }
        assert_eq!(
            frames_at(&samples, caught_up + 48_000, caught_up + 96_000, 0.7),
            48_000,
            "microphone plus system after the stall"
        );
    }

    /// A device clock that jumps 5 s ahead mid-session (a genuine timeline
    /// fault, with the output keeping pace): the loss is reported once, the
    /// source re-anchors from its capture times, and its recovery is
    /// reported. The producer is never retired.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_source_clock_jump_re_anchors_and_recovers_without_retiring() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let mut microphone = signal_packets(epoch, 0, 48_000 * 9, 480, |_| (0.2, 0.2));
        for packet in microphone.iter_mut().skip(200) {
            packet.timestamp_micros += 5_000_000;
        }
        // The fault under test is the device clock's jump, judged on
        // placement times; the playout delay is only the scheduling slack the
        // bus and the fixture's sender share. 50 ms was too little on a
        // loaded CI runner: the sender once sent a packet 60 ms late and the
        // bus rightly played silence for it (release 68faba84f), and a
        // starved local run stalled the bus writer 108 ms. This test runs at
        // the shipped system-audio playout delay (150 ms) instead.
        let (bus, evidence) = start_observed_bus_with_trace(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            SessionAudioOptions {
                playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                ..SessionAudioOptions::default()
            },
            None,
            Some((288_000, 384_000)),
        )
        .await;
        set_mix_window(&evidence, 288_000, 384_000);
        bus.wait_for_frames(48_000 * 8).await;
        let observation = bus.session.observation(false);
        assert!(bus.session.microphone_owner_present(), "never retired");
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        report_mix_evidence(
            "source-clock-recovery",
            &evidence,
            &samples,
            (0.2, 0.2),
            0.0,
        );
        assert_eq!(
            observation
                .losses
                .iter()
                .map(|loss| loss.reason)
                .collect::<Vec<_>>(),
            vec![SourceLossReason::TimelineRejected],
            "reported once"
        );
        assert_eq!(observation.recoveries.len(), 1, "{observation:?}");
        let gap = observation.recoveries[0].gap_ms;
        assert!((1_900..=3_000).contains(&gap), "gap {gap} ms");
        assert_eq!(observation.input_state, NativeAudioInputState::Live);
        assert!(observation.output_stalls.is_empty(), "the output kept pace");
        assert_eq!(
            frames_at(&samples, 288_000, 384_000, 0.2),
            96_000,
            "placed again from its capture times"
        );
    }

    /// Model the FIFO consumption boundary without sleeping: no chunks are
    /// drained for 30 seconds, while hardware timestamps keep advancing. On
    /// resume, consume every owed chunk (silence included), then live PCM.
    #[test]
    fn thirty_second_reader_stall_recovers_without_repeated_mic_reanchors() {
        let epoch = Instant::now();
        let mut timeline = AudioTimeline::new();
        let mut clock = None;
        let mut stall = OutputStall::default();
        let mut fault = TimelineFault::default();
        let mut last_placed = epoch;
        let mut reanchors = 0;
        let mut recovered = false;
        let mut heard_live = false;
        let packets = signal_packets(epoch, 0, 48_000 * 33, 480, |_| (0.2, 0.2));
        for (index, frame) in packets.into_iter().enumerate() {
            let now = frame.captured_at;
            let wall_cursor = (index as u64 + 1) * 480;
            stall.observe(
                now,
                wall_cursor.saturating_sub(timeline.cursor()),
                BusWritten::default(),
            );
            timeline.discard_before(wall_cursor.saturating_sub(MAX_BUFFERED_FRAMES));
            let source_clock = clock.get_or_insert_with(|| SourceClock::new(&frame, epoch));
            let (start, frames) = source_clock.interval(&frame).unwrap();
            assert_eq!(start, index as u64 * 480, "capture alignment must not move");
            let outcome = timeline.push_outcome(0, start, resample_frame(frame, frames));
            if outcome == PushOutcome::Placed {
                last_placed = now;
                recovered |= fault.recovered(now).is_some();
            } else if now.duration_since(last_placed) >= Duration::from_secs(2) {
                fault.begin(now, last_placed);
                if fault.reanchor_after_output_catches_up(now, &stall) {
                    reanchors += 1;
                    clock = None;
                }
            }
            // The reader runs for one second, pauses for thirty, then drains
            // its backlog. The cursor advances only by written PCM chunks.
            if !(100..3100).contains(&index) {
                while timeline.cursor() < wall_cursor {
                    let position = timeline.cursor();
                    let samples = timeline.render_chunk();
                    if (48_000 * 2..48_000 * 30).contains(&position) {
                        assert!(samples.iter().all(|sample| *sample == 0.0));
                    }
                    if position >= 48_000 * 32 {
                        heard_live |= samples.iter().any(|sample| *sample > 0.1);
                    }
                }
            } else {
                assert_eq!(
                    reanchors, 0,
                    "a stalled cursor cannot be fixed by reanchoring"
                );
            }
        }
        assert!(reanchors <= 2);
        assert!(recovered, "placement must close the timeline fault");
        assert!(
            heard_live,
            "fresh mic PCM must return after the reader resumes"
        );
        assert!(fault.since.is_none());
        assert!(stall.episode.is_none());
    }

    /// Mono samples as stereo packets of `packet_frames`, stamped like a
    /// real device from `epoch`.
    fn mono_packets(epoch: Instant, mono: &[f32], packet_frames: usize) -> Vec<AudioFrame> {
        signal_packets(epoch, 0, mono.len(), packet_frames, |position| {
            (mono[position], mono[position])
        })
    }

    /// Plan 076, the owner's stream 2: a Twitch tab plays the stream 3.16 s
    /// behind while System audio is on, so the microphone comes back through
    /// it. The echo guard pauses system audio (the slot ramps out and a pause
    /// is reported with the lag) and the microphone is untouched.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_echo_guard_pauses_system_audio_that_carries_the_stream_back() {
        use crate::echo_guard::fixtures::{looped, music, speech};
        let seconds = 22.0;
        let voice = speech(seconds, 7, 0.25);
        let system_signal = looped(&voice, &music(seconds, 0.12), 3.16, 0.5);
        let epoch = Instant::now() + Duration::from_millis(100);
        let bus = start_bus(
            epoch,
            Some(mono_packets(epoch, &voice, 480)),
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            mono_packets(epoch, &system_signal, 960),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while system.observation().attached {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the guard paused system audio");
        let pause = system.claim_echo_pause().expect("a pause is reported");
        assert!(pause.lag_ms.abs_diff(3_160) <= 30, "{pause:?}");
        assert_eq!(system.claim_loss(), None, "a pause is not a loss");
        let cutover = pause.at_sample as usize;
        bus.wait_for_frames(cutover + 48_000).await;
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        // The microphone path flushes near-silent samples to zero, so compare
        // within a hair; any system audio left would be orders larger.
        let after = cutover + RAMP_FRAMES as usize;
        let worst = (after..cutover + 48_000)
            .map(|frame| (samples[frame * 2] - voice[frame]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            worst <= 1.0e-4,
            "after the pause the output is the microphone alone (worst {worst})"
        );
    }

    /// What the bus has written, in frames: `frames` captured and lost.
    fn lost(frames: u64) -> BusWritten {
        BusWritten {
            lost: PerSource {
                microphone: frames,
                system: 0,
            },
            ..BusWritten::default()
        }
    }

    /// The microphone lost `frames` and had `silence` written in all.
    fn microphone_wrote(frames: u64, silence: u64) -> BusWritten {
        BusWritten {
            microphone_silence: silence,
            ..lost(frames)
        }
    }

    /// W162: sound is said to be missing once a second of it is, however short
    /// each gap was, then when it has doubled, and at the end what the take
    /// ended with.
    #[test]
    fn missing_sound_is_said_once_it_adds_up_when_it_doubles_and_at_the_end() {
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);
        let mut missing = MissingSound::default();
        let mut now_missing = |ms: u64, now, finished| {
            missing.frames = ms * 48;
            missing.claim(now, finished)
        };
        assert_eq!(now_missing(0, at(1), false), None);
        assert_eq!(now_missing(990, at(2), false), None);
        assert_eq!(now_missing(1_010, at(3), false), Some(1_010));
        assert_eq!(now_missing(1_900, at(30), false), None, "not doubled");
        assert_eq!(now_missing(4_000, at(31), false), Some(4_000));
        assert_eq!(now_missing(9_000, at(40), false), None, "too soon");
        assert_eq!(now_missing(9_000, at(46), false), Some(9_000));
        // W424: the end says the whole amount, however little was added.
        assert_eq!(now_missing(9_900, at(50), true), Some(9_900));
        assert_eq!(MissingSound::default().claim(t0, true), None);
        let mut little = MissingSound {
            frames: 990 * 48,
            ..MissingSound::default()
        };
        assert_eq!(little.claim(t0, true), None, "not news at the end either");
    }

    /// W424: what a source loses while it is muted was silent anyway.
    #[test]
    fn sound_lost_while_muted_is_not_missing() {
        let of = |microphone, system| PerSource { microphone, system };
        let mut missing = MissingSound::default();
        missing.note(of(0, 0), || unreachable!("nothing was lost"));
        missing.note(of(48_000, 0), || (false, false));
        assert_eq!(missing.frames, 48_000);
        missing.note(of(480_000, 24_000), || (true, false));
        assert_eq!(missing.frames, 48_000, "the microphone was muted");
        missing.note(of(480_000, 24_000), || unreachable!("nothing new"));
        missing.note(of(528_000, 480_000), || (false, true));
        assert_eq!(missing.frames, 96_000, "system audio was muted");
        missing.note(of(528_000, 576_000), || (false, false));
        assert_eq!(missing.frames, 120_000, "now system audio misses most");
    }

    /// W162: a stall that never ends counts while it lasts, and what it costs
    /// is counted once when it does end.
    #[test]
    fn an_open_stall_already_counts_as_missing_sound() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let silence = |frames| BusWritten {
            microphone_silence: frames,
            ..lost(0)
        };
        let mut stall = OutputStall::default();
        stall.observe(t0, 480, silence(0));
        assert_eq!(stall.sound_missing(silence(0)).most(), 0);
        // The bus did not run for 2 s with a microphone delivering until then.
        stall.note_pause(BusPause::noticed(
            ms(2_000),
            t0 + ms(2_000),
            silence(0),
            Some(t0),
            None,
        ));
        stall.observe(t0 + ms(2_000), 96_000, silence(0));
        assert_eq!(stall.sound_missing(silence(48_000)).most(), 48_000);
        // More silence than the pause lasted is not the pause's.
        assert_eq!(stall.sound_missing(silence(200_000)).most(), 96_000);
        assert!(
            stall
                .observe(t0 + ms(2_100), 480, silence(96_000))
                .is_some()
        );
        assert_eq!(stall.sound_missing(silence(96_000)).most(), 96_000);
        // A later loss adds to it, a later silence of the microphone does not.
        let later = BusWritten {
            microphone_silence: 400_000,
            ..lost(480)
        };
        assert_eq!(stall.sound_missing(later).most(), 96_480);
    }

    /// W162: each source's loss counts once, and two that miss the same two
    /// seconds miss two seconds, not four and not one.
    #[test]
    fn two_sources_in_one_pause_miss_its_sound_once() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut stall = OutputStall::default();
        // Lost and silent before the pause: 1 s of the microphone's silence is
        // nobody's loss.
        let before = BusWritten {
            microphone_silence: 48_000,
            ..lost(960)
        };
        stall.observe(t0, 480, before);
        assert_eq!(stall.sound_missing(before).most(), 960);
        let now = t0 + ms(2_000);
        stall.note_pause(BusPause::noticed(
            ms(2_000),
            now,
            before,
            Some(t0),
            Some(t0),
        ));
        stall.observe(now, 96_000, before);
        // Of the 2 s of silence, 1 s was captured and came too late.
        let after = BusWritten {
            lost: PerSource {
                microphone: 960 + 48_000,
                system: 48_000,
            },
            microphone_silence: 48_000 + 96_000,
            system_silence: 96_000,
        };
        assert_eq!(stall.sound_missing(after).most(), 960 + 96_000);
        stall.observe(t0 + ms(2_100), 480, after);
        assert_eq!(stall.sound_missing(after).most(), 960 + 96_000);
    }

    /// W162: a device whose driver drops packets, or whose clock drifts, loses
    /// sound on a fast computer too, so that is never blamed on a slow one.
    #[test]
    fn what_a_capture_drops_is_not_blamed_on_a_slow_computer() {
        let mut timeline = AudioTimeline::new();
        timeline.losses.producer_queue_full = 480_000;
        timeline.losses.discarded_stale = 480_000;
        let written = BusWritten::so_far(&timeline, None, RetiredSystem::default());
        assert_eq!(OutputStall::default().sound_missing(written).most(), 0);
    }

    #[test]
    fn a_stall_is_excused_only_after_the_bus_kept_pace_and_only_for_a_while() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut stall = OutputStall::default();
        // Never kept pace (plan 070's old epoch): no episode, nothing excused.
        assert_eq!(stall.observe(t0, 480_000, lost(0)), None);
        assert!(!stall.output_behind(t0));
        // Kept pace, then 250 ms behind: an episode that began 250 ms ago.
        assert_eq!(stall.observe(t0, 480, lost(0)), None);
        assert_eq!(stall.observe(t0 + ms(100), 12_000, lost(10)), None);
        assert!(stall.output_behind(t0 + ms(200)));
        assert_eq!(stall.observe(t0 + ms(2_000), 96_000, lost(20_000)), None);
        // Issue #3214: every write that waited on the reader counts, not only
        // the longest one.
        stall.note_write_wait(ms(1_200));
        stall.note_write_wait(ms(900));
        stall.note_write_wait(ms(40));
        assert!(
            !stall.output_behind(t0 + Duration::from_secs(16)),
            "stuck, not stalled"
        );
        let report = stall
            .observe(t0 + ms(3_100), 480, lost(48_010))
            .expect("caught up ends the episode");
        assert_eq!(
            report,
            OutputStallReport {
                duration_ms: 3_250,
                max_lag_ms: 2_000,
                lost_ms: 1_000,
                ended_at: t0 + ms(3_100),
                write_wait_ms: 2_140,
                unwatched_ms: 0,
            }
        );
        // A wait the output kept pace after is ordinary, not the next stall's.
        stall.note_write_wait(ms(5_000));
        assert_eq!(stall.observe(t0 + ms(3_150), 480, lost(0)), None);
        assert!(!stall.output_behind(t0 + ms(3_200)));
        // A busy machine wakes the bus tens of ms late: that is caught up.
        assert_eq!(stall.observe(t0 + ms(4_000), 12_000, lost(0)), None);
        let next = stall
            .observe(t0 + ms(5_000), 3_000, lost(0))
            .expect("the next episode ends");
        assert_eq!(next.write_wait_ms, 0);
    }

    /// Issue #3214: this computer stopped the whole backend for 2.5 s right
    /// after the microphone's last buffer. The bus, which looks every few ms,
    /// saw none of that time, so it is not the microphone's silence; before,
    /// it read as 2.5 s without a buffer and retired a working microphone.
    #[test]
    fn time_the_bus_did_not_run_is_not_a_source_stall() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let timeout = crate::audio::NATIVE_AUDIO_SOURCE_STALL_TIMEOUT;
        let reason = |activity: &SourceActivity, now: Instant| {
            microphone_loss_reason(
                false,
                now.saturating_duration_since(activity.arrival),
                now.saturating_duration_since(activity.live),
                timeout,
            )
        };
        let mut watch = BusWatch::new(t0);
        // Turns a busy machine wakes late are ordinary scheduling.
        for turn in 1..=10 {
            assert_eq!(watch.look(t0 + ms(turn * 20)), Duration::ZERO);
        }
        let mut activity = SourceActivity::new(t0 + ms(200));
        let resumed = t0 + ms(200 + 2_500);
        let unwatched = watch.look(resumed);
        assert_eq!(unwatched, ms(2_500));
        assert_eq!(
            reason(&activity, resumed),
            Some(SourceLossReason::CaptureStopped),
            "what the bus did before"
        );
        activity.excuse_unwatched(unwatched, resumed);
        assert_eq!(reason(&activity, resumed), None);
        // A microphone that really stopped then is still found, once the bus
        // has watched it stay silent: 250 ms of the pause counted.
        let mut now = resumed;
        while reason(&activity, now).is_none() {
            now += ms(20);
            assert_eq!(watch.look(now), Duration::ZERO);
        }
        assert_eq!(now - resumed, ms(1_760));
    }

    /// Issue #3214: a bus that keeps running 300 ms late still retires a
    /// microphone that stopped; only the time past 250 ms of each gap is
    /// excused.
    #[test]
    fn a_starved_bus_still_retires_a_stopped_source() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut watch = BusWatch::new(t0);
        let mut activity = SourceActivity::new(t0);
        let mut now = t0;
        loop {
            now += ms(300);
            let unwatched = watch.look(now);
            assert_eq!(unwatched, ms(300));
            activity.excuse_unwatched(unwatched, now);
            if microphone_loss_reason(
                false,
                now.saturating_duration_since(activity.arrival),
                now.saturating_duration_since(activity.live),
                crate::audio::NATIVE_AUDIO_SOURCE_STALL_TIMEOUT,
            )
            .is_some()
            {
                break;
            }
        }
        assert_eq!(now - t0, ms(2_400));
    }

    /// Issue #3214: time the bus did not run is the stall's evidence, and only
    /// the silence it left in the output is a loss.
    #[test]
    fn a_pause_loses_only_what_its_sources_did_not_deliver() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let paused = |now: Instant, unwatched: Duration, written: BusWritten| {
            BusPause::noticed(unwatched, now, written, now.checked_sub(unwatched), None)
        };
        let mut stall = OutputStall::default();
        // A pause before the bus ever kept pace opens no episode, and is not
        // carried into a later one.
        stall.note_pause(paused(t0, ms(1_000), lost(0)));
        assert_eq!(stall.observe(t0, 480_000, lost(0)), None);
        assert_eq!(stall.observe(t0, 480, lost(0)), None);

        // The bus did not run for 2.5 s and nor did the capture: on its next
        // turn the cursor trails the wall clock by that. It catches up 100 ms
        // later, writing that stretch as silence and having dropped 50 ms
        // that arrived meanwhile. The silence before the pause is not its.
        let before = microphone_wrote(0, 9_600);
        stall.note_pause(paused(t0 + ms(2_510), ms(2_500), before));
        assert_eq!(stall.observe(t0 + ms(2_510), 120_480, before), None);
        let report = stall
            .observe(
                t0 + ms(2_610),
                480,
                microphone_wrote(2_400, 9_600 + 122_400),
            )
            .expect("caught up ends the episode");
        assert_eq!(report.unwatched_ms, 2_500);
        assert_eq!(report.lost_ms, 2_550);
        assert_eq!(report.write_wait_ms, 0);
        assert_eq!(report.duration_ms, 2_610);

        // The dev app's shape: the capture thread caught up after a 2 s pause
        // and handed over 1.2 s it had captured meanwhile, which the trailing
        // output dropped. That audio is inside the pause's 2 s of silence and
        // counts once.
        let before = lost(0);
        stall.note_pause(paused(t0 + ms(5_000), ms(2_000), before));
        assert_eq!(stall.observe(t0 + ms(5_000), 101_760, before), None);
        let report = stall
            .observe(t0 + ms(5_000), 480, microphone_wrote(57_600, 96_000))
            .expect("caught up ends the episode");
        assert_eq!((report.duration_ms, report.lost_ms), (2_120, 2_000));

        // A capture worker kept running and its buffers were still queued:
        // the pause is reported in the log, but nothing is silent.
        stall.note_pause(paused(t0 + ms(8_000), ms(500), before));
        assert_eq!(stall.observe(t0 + ms(8_000), 24_480, before), None);
        let report = stall
            .observe(t0 + ms(8_020), 480, before)
            .expect("caught up ends the episode");
        assert_eq!((report.unwatched_ms, report.lost_ms), (500, 0));
        assert!(report.mostly_unwatched());

        // When catch-up writes more silence than the bus pause itself lasted
        // and no captured audio was dropped while behind, lost_ms is capped at
        // unwatched_ms rather than blaming later quiet time on the pause.
        stall.note_pause(paused(t0 + ms(12_000), ms(2_000), before));
        assert_eq!(stall.observe(t0 + ms(12_000), 96_480, before), None);
        let report = stall
            .observe(t0 + ms(12_900), 480, microphone_wrote(0, 134_400))
            .expect("caught up ends the episode");
        assert_eq!((report.unwatched_ms, report.lost_ms), (2_000, 2_000));
        assert_eq!(report.duration_ms, 2_910);
    }

    /// System audio delivers nothing on Windows while the computer plays
    /// nothing, and a session may have no microphone: only a source that was
    /// delivering when the bus stopped can lose audio to the pause.
    #[test]
    fn a_pause_blames_only_sources_that_were_delivering() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let now = t0 + ms(10_000);
        let after = BusWritten {
            microphone_silence: 120_000,
            system_silence: 96_000,
            ..lost(0)
        };
        let noticed = |microphone, system| {
            BusPause::noticed(ms(2_500), now, BusWritten::default(), microphone, system)
        };
        let just_before = Some(t0 + ms(7_400));
        let long_before = Some(t0 + ms(3_000));
        assert_eq!(noticed(just_before, None).silence(after), 120_000);
        assert_eq!(noticed(None, just_before).silence(after), 96_000);
        assert_eq!(noticed(just_before, just_before).silence(after), 120_000);
        assert_eq!(noticed(None, long_before).silence(after), 0);
        assert_eq!(noticed(None, None).silence(after), 0);
    }

    /// A system slot that leaves before the output catches up takes its
    /// timeline with it. The hole it wrote is still reported.
    #[test]
    fn a_retired_system_slot_keeps_its_part_of_the_stall() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let microphone = AudioTimeline::new();
        let mut system = AudioTimeline::new();
        system.counters.generated_frames = 9_600;
        let retired = RetiredSystem::default();
        let before = BusWritten::so_far(&microphone, None, retired.with(&system));
        let mut stall = OutputStall::default();
        assert_eq!(stall.observe(t0, 480, before), None);
        let resumed = t0 + ms(2_000);
        stall.note_pause(BusPause::noticed(
            ms(2_000),
            resumed,
            before,
            None,
            Some(t0),
        ));
        assert_eq!(stall.observe(resumed, 96_480, before), None);
        // It writes the pause as silence, loses 50 ms more, and leaves.
        system.counters.generated_frames += 96_000;
        system.losses.dropped_output_behind += 2_400;
        let retired = retired.with(&system);
        drop(system);
        let report = stall
            .observe(
                resumed + ms(100),
                480,
                BusWritten::so_far(&microphone, None, retired),
            )
            .expect("caught up ends the episode");
        assert_eq!(report.lost_ms, 2_000);
        // A slot attached later adds to it.
        let mut next = AudioTimeline::new();
        next.counters.generated_frames = 480;
        assert_eq!(
            retired.with(&next),
            RetiredSystem {
                lost: 2_400,
                silence: 106_080
            }
        );
    }

    /// Issue #3214: the bus stops for half a second while the microphone's
    /// capture keeps running. Its buffers wait in the queue and are written
    /// once the bus runs again, so no audio is reported missing. A busy host
    /// can lose PCM of its own, so an attempt that did proves nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pause_its_capture_ran_through_loses_no_audio() {
        const PAUSE_AT: usize = 72_000;
        let mut lost_pcm = Vec::new();
        for _ in 0..4 {
            let epoch = Instant::now() + Duration::from_millis(100);
            let microphone = signal_packets(epoch, 0, 48_000 * 10, 480, |_| (0.2, 0.2));
            let bus = start_bus(
                epoch,
                Some(microphone),
                AudioProcessingSettings::default(),
                SessionAudioOptions::default(),
            )
            .await;
            bus.session.handle.shared.lock().unwrap().bus_pause_fixture =
                Some((PAUSE_AT as u64, Duration::from_millis(500)));
            bus.wait_for_frames(PAUSE_AT + 48_000 * 2).await;
            assert!(
                bus.session
                    .handle
                    .shared
                    .lock()
                    .unwrap()
                    .bus_pause_fixture
                    .is_none(),
                "the bus paused"
            );
            let observation = bus.session.observation(false);
            let (bytes, _) = bus.finish();
            let samples = decode(&bytes);
            let silent = frames_at(&samples, 24_000, PAUSE_AT + 48_000 * 2, 0.0);
            if silent > 0 {
                lost_pcm.push(silent);
                continue;
            }
            assert_eq!(observation.output_stalls, vec![], "nothing was silent");
            assert_eq!(observation.losses, vec![]);
            return;
        }
        panic!("every attempt lost PCM: {lost_pcm:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn late_system_attach_is_silent_before_and_sample_aligned_after() {
        for _ in 0..4 {
            let epoch = Instant::now() + Duration::from_millis(100);
            let bus = start_bus(
                epoch,
                None,
                AudioProcessingSettings::default(),
                system_options(),
            )
            .await;
            let system = bus.session.system_audio();
            // S0's shape: 960-frame buffers from t=0. They queue in the
            // producer while the switch is still off.
            let producer = prepare_system(
                &system,
                signal_packets(epoch, 0, 96_000, 960, system_signal),
                quiet_failure(),
            )
            .await;
            tokio::time::sleep_until((epoch + Duration::from_millis(300)).into()).await;
            let cutover = bus.session.attach_system(producer).await.unwrap() as usize;
            assert_eq!(
                cutover % CHUNK_FRAMES,
                0,
                "attach lands on a chunk boundary"
            );
            assert!(system.observation().attached);
            bus.wait_for_frames(cutover + 24_000).await;
            let observation = system.observation();
            let (bytes, _) = bus.finish();
            let samples = decode(&bytes);
            if observation.captured_frames < 23_000 {
                continue; // The burst lost frames to scheduling; retry.
            }
            assert!(
                samples[..cutover * 2].iter().all(|sample| *sample == 0.0),
                "nothing from the queued burst leaks before the attach boundary"
            );
            for position in cutover + RAMP_FRAMES as usize..cutover + 24_000 {
                let (left, right) = system_signal(position);
                assert_eq!(
                    (samples[position * 2], samples[position * 2 + 1]),
                    (left, right),
                    "system sample {position} is placed at its capture position"
                );
            }
            // The 5 ms ramp in starts from zero at the boundary.
            assert_eq!(samples[cutover * 2], 0.0);
            let (left, _) = system_signal(cutover + 120);
            assert!((samples[(cutover + 120) * 2] - left * 0.5).abs() < 1.0e-6);
            return;
        }
        panic!("every attempt lost PCM to scheduling");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn detaching_system_audio_ramps_to_zero_without_a_click_and_keeps_the_mic() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 144_000, 512, |_| (0.2, 0.2));
        let bus = start_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 144_000, 960, |_| (0.5, 0.25)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        tokio::time::sleep_until((epoch + Duration::from_millis(600)).into()).await;
        let detached = bus.session.detach_system().await.unwrap().unwrap() as usize;
        assert!(!system.observation().attached);
        assert_eq!(
            bus.session.detach_system().await.unwrap(),
            None,
            "idempotent"
        );
        wait_until(
            || system.owned_producer_count() == 0,
            "system capture close",
        )
        .await;
        bus.wait_for_frames(detached + 9_600).await;
        let (bytes, status) = bus.finish();
        assert_eq!(status.counters.discarded_frames, 0, "{:?}", status.counters);
        let samples = decode(&bytes);
        let left = samples.iter().step_by(2).copied().collect::<Vec<_>>();
        assert!(
            (left[detached - 1] - 0.7).abs() < 1.0e-6,
            "mic + system before"
        );
        assert!(
            left[detached + RAMP_FRAMES as usize..detached + 9_600]
                .iter()
                .all(|sample| *sample == 0.2),
            "system off leaves exactly the microphone"
        );
        let slope = 0.5 / f32::from(RAMP_FRAMES);
        let max_step = left[1..detached + 9_600]
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_step <= slope + 1.0e-6,
            "max step {max_step} exceeds the ramp slope {slope}"
        );
    }

    /// A silent drain (PR #472) while system audio is mixed: the system slot
    /// ramps out on its own retire list (never a loss), no system attach is
    /// accepted afterwards (at the handle or at the bus), and the pipe keeps
    /// carrying paced silence until Stop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn silent_drain_detaches_system_audio_refuses_attaches_and_writes_silence() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 144_000, 512, |_| (0.2, 0.2));
        let bus = start_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 144_000, 960, |_| (0.5, 0.25)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        tokio::time::sleep_until((epoch + Duration::from_millis(600)).into()).await;
        let mixed_until = bus.session.status().sample_cursor as usize;
        assert!(bus.session.request_silent_drain());
        assert!(!bus.session.request_silent_drain(), "drain is idempotent");
        wait_until(|| !system.observation().attached, "system detach on drain").await;
        wait_until(
            || system.owned_producer_count() == 0,
            "system capture close",
        )
        .await;
        assert!(system.claim_loss().is_none(), "a drain is not a loss");

        // Refused at the handle; the capture closes on its own owner thread.
        let late = prepare_system(
            &system,
            signal_packets(epoch, 0, 144_000, 960, |_| (0.5, 0.25)),
            quiet_failure(),
        )
        .await;
        let refused = bus.session.attach_system(late).await.unwrap_err();
        assert!(refused.to_string().contains("draining"), "{refused:#}");
        wait_until(
            || system.owned_producer_count() == 0,
            "refused capture close",
        )
        .await;
        // Refused at the bus: an attach that passed the handle before the
        // drain landed.
        let late = prepare_system(
            &system,
            signal_packets(epoch, 0, 144_000, 960, |_| (0.5, 0.25)),
            quiet_failure(),
        )
        .await;
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        assert!(
            system
                .commands
                .try_send(SystemCommand::Attach {
                    producer: late,
                    acknowledgement,
                })
                .is_ok()
        );
        let refused = tokio::time::timeout(Duration::from_secs(5), receipt)
            .await
            .expect("bus answers a queued attach")
            .expect("bus acknowledges, never drops, a queued attach")
            .unwrap_err();
        assert!(refused.to_string().contains("draining"), "{refused:#}");
        wait_until(
            || system.owned_producer_count() == 0,
            "bus-refused capture close",
        )
        .await;
        assert!(!system.observation().attached);

        let silent_from = bus.session.status().sample_cursor as usize + 2 * CHUNK_FRAMES;
        bus.wait_for_frames(silent_from + 9_600).await;
        let stopping = Instant::now();
        let (bytes, _) = bus.finish();
        assert!(
            stopping.elapsed() < Duration::from_secs(2),
            "Stop after a drain is bounded"
        );
        let samples = decode(&bytes);
        assert!(
            (samples[(mixed_until - 1) * 2] - 0.7).abs() < 1.0e-6,
            "mic + system before the drain"
        );
        assert!(
            samples[silent_from * 2..(silent_from + 9_600) * 2]
                .iter()
                .all(|sample| *sample == 0.0),
            "a draining bus writes silence, never system audio"
        );
    }

    /// A system attach racing `request_silent_drain`: whichever wins, the
    /// session ends with no system slot, no open capture, silence after the
    /// drain, and a bounded Stop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_system_attach_racing_a_silent_drain_never_survives_it() {
        let mut outcomes = (0, 0);
        for offset_ms in [0_u64, 1, 2, 5, 10, 20] {
            let epoch = Instant::now() + Duration::from_millis(100);
            let microphone = signal_packets(epoch, 0, 96_000, 512, |_| (0.2, 0.2));
            let bus = start_bus(
                epoch,
                Some(microphone),
                AudioProcessingSettings::default(),
                system_options(),
            )
            .await;
            let system = bus.session.system_audio();
            let producer = prepare_system(
                &system,
                signal_packets(epoch, 0, 96_000, 960, |_| (0.5, 0.25)),
                quiet_failure(),
            )
            .await;
            tokio::time::sleep_until((epoch + Duration::from_millis(200)).into()).await;
            let drain_handle = bus.session.switch_handle();
            let (attached, drained) = tokio::join!(bus.session.attach_system(producer), async {
                tokio::time::sleep(Duration::from_millis(offset_ms)).await;
                tokio::task::spawn_blocking(move || drain_handle.request_silent_drain())
                    .await
                    .unwrap()
            });
            assert!(drained, "offset {offset_ms}");
            match attached {
                Ok(_) => outcomes.0 += 1,
                Err(error) => {
                    assert!(error.to_string().contains("draining"), "{error:#}");
                    outcomes.1 += 1;
                }
            }
            wait_until(
                || !system.observation().attached,
                "no system slot after drain",
            )
            .await;
            wait_until(
                || system.owned_producer_count() == 0,
                "system capture close",
            )
            .await;
            assert!(system.claim_loss().is_none(), "a drain is not a loss");
            let silent_from = bus.session.status().sample_cursor as usize + 2 * CHUNK_FRAMES;
            bus.wait_for_frames(silent_from + 4_800).await;
            let stopping = Instant::now();
            let (bytes, _) = bus.finish();
            assert!(stopping.elapsed() < Duration::from_secs(2));
            let samples = decode(&bytes);
            assert!(
                samples[silent_from * 2..(silent_from + 4_800) * 2]
                    .iter()
                    .all(|sample| *sample == 0.0),
                "offset {offset_ms}: silence after the drain"
            );
        }
        assert_eq!(outcomes.0 + outcomes.1, 6);
    }

    /// Mic-only byte identity holds up to a silent drain: every chunk written
    /// before it is the reference writer's bytes, and the pipe then carries
    /// exact zeros.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn silent_drain_keeps_mic_only_bytes_identical_up_to_the_drain() {
        let reference = reference_writer_bytes();
        let mut attempts = Vec::new();
        for _ in 0..4 {
            let epoch = Instant::now() + Duration::from_millis(300);
            let packets = (0..FIXTURE_FRAMES.div_ceil(FIXTURE_PACKET))
                .map(|index| fixture_packet(index, epoch))
                .collect::<Vec<_>>();
            let bus = start_bus(
                epoch,
                Some(packets),
                fixture_settings(),
                SessionAudioOptions::default(),
            )
            .await;
            bus.wait_for_frames(96_000).await;
            // The reader holds a chunk before the bus advances its cursor
            // past it (the cursor moves after the chunk's bookkeeping), so
            // also wait for the cursor that `identical_until` reads.
            wait_until(
                || bus.session.status().sample_cursor >= 96_000,
                "the bus cursor at 96000 frames",
            )
            .await;
            // Timing is judged up to the drain: the drain itself discards
            // the microphone's buffered playout (it is capture that ended).
            let before = bus.session.status();
            let identical_until = before.sample_cursor as usize;
            assert!(bus.session.request_silent_drain());
            let silent_from = bus.session.status().sample_cursor as usize + 2 * CHUNK_FRAMES;
            bus.wait_for_frames(silent_from + 24_000).await;
            let (bytes, _) = bus.finish();
            if before.counters.discarded_frames != 0 || before.counters.dropped_frames != 0 {
                attempts.push(before.counters);
                continue;
            }
            assert!(identical_until >= 96_000);
            assert_eq!(
                sha256_hex(&bytes[..identical_until * 8]),
                sha256_hex(&reference[..identical_until * 8]),
                "mic-only bytes before the drain differ from the reference writer"
            );
            assert!(
                bytes[silent_from * 8..(silent_from + 24_000) * 8]
                    .iter()
                    .all(|byte| *byte == 0),
                "a draining bus writes exact zeros"
            );
            return;
        }
        panic!("every attempt lost PCM to scheduling: {attempts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mixed_sum_is_limited_counted_stereo_and_the_caption_tap_hears_only_the_mic() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 72_000, 512, |_| (0.6, 0.6));
        let (bus, evidence) = start_observed_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
            None,
        )
        .await;
        set_mix_window(&evidence, 40_000, 40_001);
        let tapped = Arc::new(std::sync::Mutex::new(Vec::<f32>::new()));
        let tap = tapped.clone();
        bus.session.handle.shared.lock().unwrap().caption_observer =
            Some(Arc::new(move |frame: &AudioFrame| {
                tap.lock().unwrap().extend_from_slice(&frame.samples);
            }));
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 72_000, 960, |_| (0.7, -0.3)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        bus.wait_for_frames(48_000).await;
        let observation = system.observation();
        let microphone_peak = bus.session.observation(false).live_peak;
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        report_mix_evidence(
            "limited-stereo-sample",
            &evidence,
            &samples,
            (LIMITER_CEILING, LIMITER_CEILING * 0.3 / 1.3),
            1.0e-4,
        );
        assert!(
            samples
                .iter()
                .all(|sample| sample.abs() <= LIMITER_CEILING + 1.0e-6),
            "the limiter holds the -1 dBFS ceiling"
        );
        assert!(observation.mix_clipped_samples > 0, "{observation:?}");
        assert!(
            (observation.live_peak - 0.7).abs() < 0.002,
            "{observation:?}"
        );
        assert!(
            (microphone_peak - 0.6).abs() < 0.002,
            "mic meter is pre-sum"
        );
        // Steady state: the linked limiter keeps the stereo image (L = mic
        // 0.6 + 0.7, R = mic 0.6 - 0.3) and the ceiling on the loud side.
        let (left, right) = (samples[40_000 * 2], samples[40_000 * 2 + 1]);
        assert!((left - LIMITER_CEILING).abs() < 1.0e-4, "{left}");
        assert!((right / left - 0.3 / 1.3).abs() < 1.0e-4, "{left} {right}");
        let tapped = tapped.lock().unwrap();
        assert!(tapped.len() >= 40_000 * 2);
        assert!(
            tapped.iter().all(|sample| *sample == 0.0 || *sample == 0.6),
            "captions and voice activity hear only the processed microphone"
        );
    }

    /// Plan 200 A2 on the real bus: a microphone-only session at +12 dB is
    /// limited under the -1 dBFS ceiling and counts its clipped samples
    /// (`audioMixClippedSamples`), with no system audio attached.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hot_mic_only_session_is_limited_and_counted() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 48_000, 512, |position| {
            let sample = 0.5 * (std::f32::consts::TAU * 440.0 * position as f32 / 48_000.0).sin();
            (sample, sample)
        });
        let bus = start_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 12.0,
                muted: false,
            },
            SessionAudioOptions::default(),
        )
        .await;
        bus.wait_for_frames(24_000).await;
        let observation = bus.session.system_audio().observation();
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        assert!(
            samples
                .iter()
                .all(|sample| sample.abs() <= LIMITER_CEILING + 1.0e-6),
            "the limiter holds the -1 dBFS ceiling"
        );
        assert!(samples.iter().any(|sample| sample.abs() > 0.85));
        assert!(!observation.attached);
        assert!(observation.mix_clipped_samples > 0, "{observation:?}");
    }

    /// Amplitude of `hz` in one channel of interleaved stereo: Goertzel over
    /// a whole number of cycles, so a pure tone reads its peak and a tone at
    /// another whole-cycle frequency reads zero.
    fn tone_amplitude(samples: &[f32], channel: usize, hz: f64) -> f64 {
        let coefficient =
            2.0 * (std::f64::consts::TAU * hz / f64::from(NATIVE_AUDIO_SAMPLE_RATE)).cos();
        let (mut previous, mut before) = (0.0_f64, 0.0_f64);
        for frame in samples.chunks_exact(2) {
            let current = f64::from(frame[channel]) + coefficient * previous - before;
            before = previous;
            previous = current;
        }
        let power = previous * previous + before * before - coefficient * previous * before;
        2.0 * power.max(0.0).sqrt() / (samples.len() / 2) as f64
    }

    #[test]
    fn source_iso_fixture_gate_coordinates_unequal_packets_before_render() {
        let gate = Arc::new(MixFixtureGate::default());
        gate.arm();
        let stop = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = mpsc::channel();
        let workers = [
            (SourceRole::Microphone, 512_u64),
            (SourceRole::System, 960_u64),
        ]
        .map(|(role, packet)| {
            let gate = gate.clone();
            let stop = stop.clone();
            let done = done_tx.clone();
            thread::spawn(move || {
                let result: io::Result<()> = (|| {
                    for end in (1..=48_000_u64.div_ceil(packet)).map(|index| index * packet) {
                        if !gate.permit_packet(end, &stop)? {
                            break;
                        }
                        gate.delivered(role, end);
                    }
                    Ok(())
                })();
                let _ = done.send(result);
            })
        });
        let mut result = Ok(());
        let draining = AtomicBool::new(false);
        for cursor in (0..48_000).step_by(CHUNK_FRAMES) {
            result = gate.before_ingest(cursor, &stop, &draining);
            if result.is_err() {
                break;
            }
            let state = gate.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state
                .delivered
                .iter()
                .all(|end| *end >= cursor + CHUNK_FRAMES as u64 && *end <= cursor + 4096)
            {
                result = Err(io::Error::other(
                    "fixture readiness or producer bound violated",
                ));
                break;
            }
        }
        stop.store(true, Ordering::Release);
        gate.changed.notify_all();
        let completed = (0..2)
            .map(|_| done_rx.recv_timeout(Duration::from_secs(3)))
            .collect::<Vec<_>>();
        // Readiness waits observe Stop and have their own absolute deadline;
        // finish both owned workers before reporting any assertion failure.
        for worker in workers {
            worker.join().expect("fixture producer reaped");
        }
        result.unwrap();
        for completion in completed {
            completion.unwrap().unwrap();
        }
    }

    /// Plan 157. Also consumed by smoke:separate-source-fixture. The real bus
    /// mixes a 440 Hz microphone with a 1 kHz system source while the
    /// production tap wiring (`prepare_source_audio_taps`, `role_audio_fifo`)
    /// feeds the ISO muxer inputs. Read where each muxer reads, the Camera
    /// input is the processed microphone alone, the Screen input is the
    /// system contribution alone (stereo kept), and the two sum to the
    /// Combined mix sample for sample on the Combined timeline. A swap at any
    /// junction (bus offer, tap assignment, muxer input) fails here, with no
    /// track title to hide behind. The smoke encodes the dumped PCM per role.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn source_iso_audio_artifact_fixture() {
        use crate::source_iso::{
            RecordingRole, SourceIsoFile, SourceIsoPlan, prepare_source_audio_taps, role_audio_fifo,
        };
        // Mirrored in scripts/smoke-separate-source-fixture.mjs.
        const MICROPHONE_HZ: f64 = 440.0;
        const SYSTEM_HZ: f64 = 1_000.0;
        const MICROPHONE_AMPLITUDE: f64 = 0.5;
        const SYSTEM_AMPLITUDE: f64 = 0.3;
        // The smoke's video legs are 3 s; the extra half second covers
        // `-shortest`. The sources run a second longer so neither stalls.
        const FRAMES: usize = 168_000;
        // One steady second: whole cycles of both tones, past the attach ramp.
        const WINDOW: std::ops::Range<usize> = 48_000..96_000;
        let tone = |hz: f64, amplitude: f64, position: usize| {
            let phase = (position % 48_000) as f64 / 48_000.0;
            (amplitude * (std::f64::consts::TAU * hz * phase).sin()) as f32
        };
        let epoch = Instant::now() + Duration::from_millis(500);
        let mut observation = MixTestObservation::new(epoch, system_options().playout_delay);
        observation.trace = Some(MixWindowTrace::new(WINDOW.start as u64, WINDOW.end as u64));
        observation.window = Some((WINDOW.start as u64, WINDOW.end as u64));
        observation.fixture_gate = Some(Arc::new(MixFixtureGate::default()));
        let evidence = Arc::new(std::sync::Mutex::new(observation));
        let bus = start_bus_observed(
            epoch,
            Some(signal_packets(epoch, 0, FRAMES + 48_000, 512, |position| {
                let sample = tone(MICROPHONE_HZ, MICROPHONE_AMPLITUDE, position);
                (sample, sample)
            })),
            AudioProcessingSettings::default(),
            system_options(),
            None,
            Some(evidence.clone()),
        )
        .await;
        let plan = SourceIsoPlan::of_cameras(true, &["Face", "Desk"]);
        let session_id = format!("audio-fixture-{}", uuid::Uuid::new_v4());
        let taps = Arc::new(prepare_source_audio_taps(&session_id, &plan).unwrap());
        assert_eq!(
            role_audio_fifo(&taps, RecordingRole::Combined),
            None,
            "the Combined muxer reads the bus FIFO, never a tap"
        );
        // Read exactly where each ISO muxer reads.
        let files: [SourceIsoFile; 3] = plan.files().collect::<Vec<_>>().try_into().unwrap();
        let readers = files.map(|file| {
            let path = role_audio_fifo(&taps, file)
                .unwrap_or_else(|| panic!("the {file:?} muxer has no audio input"));
            (path.clone(), spawn_fifo_reader(path).0)
        });
        // Armed before the epoch, as the start path does: the taps see every
        // chunk the bus writes.
        bus.session.set_source_taps(taps.clone());
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, FRAMES + 48_000, 960, |position| {
                let sample = tone(SYSTEM_HZ, SYSTEM_AMPLITUDE, position);
                (sample, sample * 0.5)
            }),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        bus.wait_for_frames(FRAMES).await;
        let (combined, status) = bus.finish();
        let (microphone_reports, system_report) = taps.close_all();
        let [screen, camera, second_camera] = readers.map(|(path, reader)| {
            let bytes = reader.join().unwrap();
            let _ = crate::fifo::cleanup(&path);
            bytes
        });
        if let Some(directory) =
            std::env::var_os("VIDEORC_SOURCE_ISO_ARTIFACT_DIR").map(PathBuf::from)
        {
            std::fs::create_dir_all(&directory).unwrap();
            for (role, bytes) in [
                ("combined", &combined),
                ("screen", &screen),
                ("camera", &camera),
                ("camera-2", &second_camera),
            ] {
                std::fs::write(directory.join(format!("audio-{role}.f32le")), bytes).unwrap();
            }
        }
        // Plan 279 M7: every Camera file carries the same microphone.
        assert!(camera == second_camera, "the second Camera file's sound");
        let (combined, screen, camera) = (decode(&combined), decode(&screen), decode(&camera));
        struct FailureTrace<'a> {
            observation: &'a Arc<std::sync::Mutex<MixTestObservation>>,
            combined: &'a [f32],
        }
        impl Drop for FailureTrace<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    let observation = self.observation.lock().unwrap_or_else(|p| p.into_inner());
                    eprintln!(
                        "source-iso-audio-failure-trace: {}",
                        serde_json::json!({
                            "observation": observation.value(),
                            "windowTrace": observation.trace.as_ref().map(|trace| trace.value(self.combined))
                        })
                    );
                }
            }
        }
        let _failure_trace = FailureTrace {
            observation: &evidence,
            combined: &combined,
        };
        {
            let observation = evidence.lock().unwrap();
            let summary = observation.value();
            eprintln!("source-iso-audio-status: {status:?}");
            eprintln!(
                "source-iso-audio-summary: {}",
                serde_json::json!({
                    "delivery": summary["delivery"],
                    "windowLossDelta": summary["windowLossDelta"],
                    "completeWindowWriteCoverage": summary["completeWindowWriteCoverage"],
                })
            );
            if let Some(directory) =
                std::env::var_os("VIDEORC_SOURCE_ISO_ARTIFACT_DIR").map(PathBuf::from)
            {
                std::fs::write(directory.join("audio-observation.json"), serde_json::to_vec_pretty(&serde_json::json!({
                    "observation": summary,
                    "windowTrace": observation.trace.as_ref().map(|trace| trace.value(&combined))
                })).unwrap()).unwrap();
            }
        }
        assert_eq!(microphone_reports.len(), 2);
        for report in &microphone_reports {
            assert_eq!(report.dropped_chunks, 0);
        }
        assert_eq!(system_report.map(|report| report.dropped_chunks), Some(0));
        assert!(
            combined.len() >= FRAMES * 2,
            "the bus wrote {}",
            combined.len()
        );
        for (role, tap) in [("screen", &screen), ("camera", &camera)] {
            // A stop may cut the last chunk after the bus wrote part of it;
            // the tap then ends on the chunk before.
            assert!(
                tap.len() <= combined.len() && combined.len() - tap.len() <= CHUNK_FRAMES * 2,
                "the {role} tap carried {} samples for {} written",
                tap.len(),
                combined.len()
            );
        }
        let range = WINDOW.start * 2..WINDOW.end * 2;
        let (combined, screen, camera) = (
            &combined[range.clone()],
            &screen[range.clone()],
            &camera[range],
        );
        // Same bus positions: the two ingredients ARE the written mix (0.8
        // peak, so the limiter never touches a sample).
        let misaligned = combined
            .iter()
            .zip(screen.iter().zip(camera))
            .position(|(mix, (system, microphone))| microphone + system != *mix);
        assert_eq!(
            misaligned, None,
            "the taps must carry the Combined sum's ingredients sample for sample"
        );
        let camera_tones = (
            tone_amplitude(camera, 0, MICROPHONE_HZ),
            tone_amplitude(camera, 0, SYSTEM_HZ),
        );
        let screen_tones = (
            tone_amplitude(screen, 0, MICROPHONE_HZ),
            tone_amplitude(screen, 0, SYSTEM_HZ),
        );
        assert!(
            (camera_tones.0 - MICROPHONE_AMPLITUDE).abs() < 0.01 && camera_tones.1 < 1.0e-3,
            "the Camera input must be the microphone alone (440 Hz {:.4}, 1 kHz {:.4})",
            camera_tones.0,
            camera_tones.1
        );
        assert!(
            (screen_tones.1 - SYSTEM_AMPLITUDE).abs() < 0.01 && screen_tones.0 < 1.0e-3,
            "the Screen input must be system audio alone (440 Hz {:.4}, 1 kHz {:.4})",
            screen_tones.0,
            screen_tones.1
        );
        assert!(
            camera.chunks_exact(2).all(|frame| frame[0] == frame[1]),
            "the microphone is folded to both channels"
        );
        assert!(
            screen
                .chunks_exact(2)
                .all(|frame| (frame[1] - frame[0] * 0.5).abs() <= 1.0e-6),
            "system audio keeps its stereo image"
        );
    }

    // ---- Plan 189 S3: the soundboard --------------------------------------

    /// A bus with the soundboard armed (its handle held, the board level
    /// set) and no press writes the mic-only bytes, byte for byte: the
    /// idle board renders nothing and the chunk takes the unchanged path.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn armed_soundboard_without_a_press_writes_the_mic_only_bytes() {
        let mut attempts = Vec::new();
        for _ in 0..4 {
            let epoch = Instant::now() + Duration::from_millis(300);
            let packets = (0..FIXTURE_FRAMES.div_ceil(FIXTURE_PACKET))
                .map(|index| fixture_packet(index, epoch))
                .collect::<Vec<_>>();
            let bus = start_bus(
                epoch,
                Some(packets),
                fixture_settings(),
                SessionAudioOptions::default(),
            )
            .await;
            let soundboard = bus.session.soundboard();
            soundboard.set_volume_db(-6.0);
            bus.wait_for_frames(FIXTURE_FRAMES).await;
            let status = bus.session.status();
            let (bytes, _) = bus.finish();
            let run = BusRun { bytes, status };
            if clean(&run) {
                assert_matches_reference(&run.bytes);
                return;
            }
            attempts.push(run.status.counters);
        }
        panic!("every attempt lost PCM to scheduling: {attempts:?}");
    }

    /// The 1 kHz fixture sound: one second at 0.5, stereo s16.
    fn fixture_sound() -> Arc<[i16]> {
        (0..48_000)
            .flat_map(|frame| {
                let value = (0.5
                    * (std::f64::consts::TAU * 1_000.0 * frame as f64 / 48_000.0).sin()
                    * 32_767.0)
                    .round() as i16;
                [value, value]
            })
            .collect::<Vec<_>>()
            .into()
    }

    /// Plan 189 S8, the fixture half of `pnpm smoke:soundboard-fixture`: the
    /// real bus with a silent microphone, the plan 157 taps armed, and the
    /// 1 kHz fixture sound pressed one second in through the production
    /// `SoundboardHandle`, as the RPC does (the press instant is the moment
    /// it arrived). The Combined write carries the tone from exactly the
    /// press sample; the microphone tap, the system tap and the caption
    /// observer never see it; a press before the epoch or after the stop is
    /// monitor only. The smoke encodes the dumped PCM.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn soundboard_artifact_fixture() {
        let mut attempts = Vec::new();
        for _ in 0..3 {
            match run_soundboard_fixture().await {
                Ok(()) => return,
                Err(late) => attempts.push(late),
            }
        }
        panic!("every attempt placed the press late (a stalled host): {attempts:?}");
    }

    /// `Err` only when the host stalled the press past its sample; every
    /// product rule is an assertion.
    async fn run_soundboard_fixture() -> Result<(), String> {
        use crate::source_iso::{
            RecordingRole, SourceIsoPlan, prepare_source_audio_taps, role_audio_fifo,
        };
        // Mirrored in scripts/smoke-soundboard-fixture.mjs.
        const TONE_HZ: f64 = 1_000.0;
        const TONE_AMPLITUDE: f64 = 0.5;
        const TONE_FRAMES: usize = 48_000;
        const PRESS_AT: Duration = Duration::from_millis(1_000);
        // Three seconds: a silent second, the tone, a silent second.
        const FRAMES: usize = 144_000;
        let epoch = Instant::now() + Duration::from_millis(500);
        // No fixture gate: it coordinates two unequal packet streams, and a
        // silent microphone has nothing to line up. A packet discarded at the
        // start is silence either way.
        let bus = start_bus(
            epoch,
            Some(signal_packets(epoch, 0, FRAMES + 48_000, 512, |_| {
                (0.0, 0.0)
            })),
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let plan = SourceIsoPlan::of_cameras(true, &["Face", "Desk"]);
        let session_id = format!("soundboard-fixture-{}", uuid::Uuid::new_v4());
        let taps = Arc::new(prepare_source_audio_taps(&session_id, &plan).unwrap());
        let readers = [RecordingRole::Screen, RecordingRole::Camera].map(|role| {
            let path = role_audio_fifo(&taps, role)
                .unwrap_or_else(|| panic!("the {role:?} muxer has no audio input"));
            (path.clone(), spawn_fifo_reader(path).0)
        });
        bus.session.set_source_taps(taps.clone());
        // The caption tap's loudest sample: must stay at digital silence.
        let caption_peak = Arc::new(std::sync::Mutex::new(0.0_f32));
        {
            let peak = caption_peak.clone();
            bus.session.handle.shared.lock().unwrap().caption_observer =
                Some(Arc::new(move |frame: &AudioFrame| {
                    let mut peak = peak.lock().unwrap();
                    for sample in &frame.samples {
                        *peak = peak.max(sample.abs());
                    }
                }));
        }
        let soundboard = bus.session.soundboard();
        soundboard.set_volume_db(0.0);
        // Before the epoch: monitor only.
        assert_eq!(
            soundboard
                .start(
                    SoundVoiceStart {
                        key: 9,
                        pcm: fixture_sound(),
                        gain: 1.0,
                        looping: false,
                    },
                    epoch - Duration::from_millis(1),
                )
                .await,
            SoundPlacement::MonitorOnly
        );
        // The press, a second in, at the instant it arrives.
        tokio::time::sleep_until(tokio::time::Instant::from_std(epoch + PRESS_AT)).await;
        let received_at = Instant::now();
        let expected = (received_at.duration_since(epoch).as_nanos()
            * u128::from(NATIVE_AUDIO_SAMPLE_RATE)
            / 1_000_000_000) as u64;
        let placement = soundboard
            .start(
                SoundVoiceStart {
                    key: 1,
                    pcm: fixture_sound(),
                    gain: 1.0,
                    looping: false,
                },
                received_at,
            )
            .await;
        let SoundPlacement::OnAir { sample, late } = placement else {
            panic!("the press must go on air: {placement:?}");
        };
        bus.wait_for_frames(FRAMES).await;
        let (combined, status) = bus.finish();
        // After the stop: monitor only.
        assert_eq!(
            soundboard
                .start(
                    SoundVoiceStart {
                        key: 2,
                        pcm: fixture_sound(),
                        gain: 1.0,
                        looping: false,
                    },
                    Instant::now(),
                )
                .await,
            SoundPlacement::MonitorOnly
        );
        let (microphone_reports, system_report) = taps.close_all();
        let microphone_report = Some(microphone_reports[0]);
        let [(screen_path, screen), (camera_path, camera)] =
            readers.map(|(path, reader)| (path, reader.join().unwrap()));
        let _ = crate::fifo::cleanup(&screen_path);
        let _ = crate::fifo::cleanup(&camera_path);
        eprintln!("soundboard-fixture-status: {status:?} placed={sample} expected={expected}");
        if late {
            return Err(format!("placed at {sample}, pressed at {expected}"));
        }
        assert_eq!(sample, expected, "the voice starts at the press sample");
        if let Some(directory) =
            std::env::var_os("VIDEORC_SOUNDBOARD_ARTIFACT_DIR").map(PathBuf::from)
        {
            std::fs::create_dir_all(&directory).unwrap();
            for (role, bytes) in [
                ("combined", &combined),
                ("microphone", &camera),
                ("system", &screen),
            ] {
                std::fs::write(directory.join(format!("audio-{role}.f32le")), bytes).unwrap();
            }
            std::fs::write(
                directory.join("sound-press.json"),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "sampleRate": NATIVE_AUDIO_SAMPLE_RATE,
                    "expectedSample": expected,
                    "placedSample": sample,
                    "toneHz": TONE_HZ,
                    "amplitude": TONE_AMPLITUDE,
                    "toneFrames": TONE_FRAMES,
                    "playoutDelayMs": system_options().playout_delay.as_millis() as u64,
                }))
                .unwrap(),
            )
            .unwrap();
        }
        assert_eq!(
            microphone_report.map(|report| report.dropped_chunks),
            Some(0)
        );
        assert_eq!(system_report.map(|report| report.dropped_chunks), Some(0));
        let (combined, screen, camera) = (decode(&combined), decode(&screen), decode(&camera));
        assert!(
            combined.len() >= FRAMES * 2,
            "the bus wrote {}",
            combined.len()
        );
        let sample = sample as usize;
        // Silent before the press: the microphone is digital silence and
        // nothing else plays.
        assert!(
            combined[..sample * 2].iter().all(|value| *value == 0.0),
            "the Combined write must be silent before the press"
        );
        // Sample-exact placement: frame 12 of a 1 kHz tone at 48 kHz is its
        // first peak (0.5 at unity gain); frame 0 is its zero crossing.
        assert_eq!(combined[sample * 2], 0.0);
        assert_eq!(combined[sample * 2 + 1], 0.0);
        assert!(
            (combined[(sample + 12) * 2] - 0.5).abs() < 1.0e-6,
            "frame 12 after the press is the tone's first peak, got {}",
            combined[(sample + 12) * 2]
        );
        assert!(
            (combined[(sample + 11) * 2] - 0.4957).abs() < 1.0e-3,
            "frame 11 after the press approaches the peak, got {}",
            combined[(sample + 11) * 2]
        );
        // The steady tone, whole cycles, at its amplitude on both channels.
        let steady = &combined[(sample + 480) * 2..(sample + TONE_FRAMES - 480) * 2];
        for channel in 0..2 {
            let amplitude = tone_amplitude(steady, channel, TONE_HZ);
            assert!(
                (amplitude - TONE_AMPLITUDE).abs() < 0.01,
                "channel {channel} tone amplitude {amplitude:.4}"
            );
        }
        // Silent again after the sound ends.
        assert!(
            combined[(sample + TONE_FRAMES + 480) * 2..]
                .iter()
                .all(|value| *value == 0.0),
            "the Combined write must be silent after the sound ends"
        );
        // The sound reaches neither ISO tap nor the caption tap.
        assert!(
            camera.iter().all(|value| *value == 0.0),
            "the microphone tap must never carry a sound"
        );
        assert!(
            screen.iter().all(|value| *value == 0.0),
            "the system tap must never carry a sound"
        );
        assert_eq!(
            *caption_peak.lock().unwrap(),
            0.0,
            "the caption tap must never hear a sound"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn silent_system_producer_is_never_retired_for_stalling() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let path =
            crate::audio::native_audio_fifo_path(&format!("mix-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let (reader, progress) = spawn_fifo_reader(path.clone());
        let video_epoch = Arc::new(SessionEpoch::new());
        video_epoch.set(epoch).unwrap();
        // A 100 ms stall timeout; the system source delivers nothing at all
        // for 1.2 s (Windows loopback while nothing plays), then plays.
        let session = attach_prepared_with(
            None,
            path,
            Some(video_epoch),
            AudioProcessingSettings::default(),
            Duration::from_millis(100),
            system_options(),
        );
        let bus = Bus {
            session,
            reader,
            progress,
            reader_goes_on: Default::default(),
            observation: None,
        };
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 57_600, 24_000, 960, system_signal),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        bus.wait_for_frames(57_600 + 19_200).await;
        let observation = system.observation();
        assert!(observation.attached, "silence is not loss");
        assert_eq!(system.claim_loss(), None);
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        assert!(samples[..57_600 * 2].iter().all(|sample| *sample == 0.0));
        let position = 57_600 + 9_600;
        assert_eq!(samples[position * 2], system_signal(position).0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_platform_failure_ramps_system_audio_out_and_the_session_continues() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let microphone = signal_packets(epoch, 0, 96_000, 512, |_| (0.2, 0.2));
        let bus = start_bus(
            epoch,
            Some(microphone),
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let failure = quiet_failure();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 96_000, 960, |_| (0.3, 0.3)),
            failure.clone(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        bus.wait_for_frames(19_200).await;
        *failure.lock().unwrap() = Some("The stream stopped with an error.".into());
        wait_until(|| !system.observation().attached, "system loss").await;
        let loss = system.claim_loss().expect("one loss event");
        assert_eq!(loss.reason, "The stream stopped with an error.");
        assert_eq!(loss.device_name, "System audio");
        assert_eq!(system.claim_loss(), None, "claimed once");
        wait_until(
            || system.owned_producer_count() == 0,
            "system capture close",
        )
        .await;
        let at = loss.at_sample as usize;
        bus.wait_for_frames(at + 9_600).await;
        assert_eq!(bus.session.input_state(), NativeAudioInputState::Live);
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        assert!((samples[(at - 1) * 2] - 0.5).abs() < 1.0e-6);
        assert!(
            samples[(at + RAMP_FRAMES as usize) * 2..(at + 9_600) * 2]
                .iter()
                .all(|sample| *sample == 0.2)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn attach_racing_stop_is_refused_and_the_capture_closes() {
        let epoch = Instant::now();
        let bus = start_bus(
            epoch,
            None,
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let first = prepare_system(&system, vec![], quiet_failure()).await;
        bus.session.attach_system(first).await.unwrap();
        // One system slot per session; a second capture cannot even open
        // while the first holds the system pool.
        let refused = system
            .prepare(
                || unreachable!("the system pool is full"),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("System audio is still opening")
        );
        bus.session.detach_system().await.unwrap();
        wait_until(|| system.owned_producer_count() == 0, "first capture close").await;
        let second = prepare_system(&system, vec![], quiet_failure()).await;
        assert_eq!(system.owned_producer_count(), 1);
        bus.session.request_stop();
        let error = system.attach(second).await.unwrap_err();
        assert!(error.to_string().contains("stopping"), "{error}");
        wait_until(
            || system.owned_producer_count() == 0,
            "refused capture close",
        )
        .await;
        assert!(!system.observation().attached);
        let _ = bus.finish();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_attached_system_source_does_not_block_a_microphone_hot_swap() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let bus = start_bus(
            epoch,
            None,
            AudioProcessingSettings::default(),
            system_options(),
        )
        .await;
        let system = bus.session.system_audio();
        let producer = prepare_system(
            &system,
            signal_packets(epoch, 0, 96_000, 960, |_| (0.3, -0.3)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(producer).await.unwrap();
        let mut initial = crate::live_source_switch::SourceSwitchCoordinator::default();
        initial.start(
            "test-session".into(),
            crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        initial.enable_microphone();
        let coordinator = Arc::new(std::sync::Mutex::new(initial));
        let request = crate::live_source_switch::SourceSwitchParams {
            session_id: "test-session".into(),
            request_id: "mic-a".into(),
            expected_source_revision: coordinator
                .lock()
                .unwrap()
                .snapshot("test-session")
                .unwrap()
                .source_revision,
            kind: crate::live_source_switch::SourceKind::Microphone,
            device_id: Some("microphone:coreaudio:7".into()),
            protected_overlay_window_ids: vec![],
            camera: None,
        };
        let cancelled = {
            let mut coordinator = coordinator.lock().unwrap();
            coordinator.admit(&request).unwrap();
            coordinator.cancellation(&request).unwrap()
        };
        let microphone = signal_packets(epoch, 0, 96_000, 480, |_| (0.2, 0.2));
        let candidate = prepare_producer_with(
            move || Ok(timed_source("microphone:coreaudio:7", microphone, None)),
            Arc::new(AtomicBool::new(false)),
            bus.session.handle.producer_count.clone(),
            spawn_owner,
            |_| {},
            true,
        )
        .await
        .unwrap();
        let (acknowledgement, receipt) = tokio::sync::oneshot::channel();
        bus.session
            .handle
            .commands
            .try_send(AudioSwitchCommand {
                purpose: HandoffPurpose::Commit,
                request,
                coordinator,
                cancelled,
                candidate: Some(candidate),
                admitted_at: Instant::now(),
                acknowledgement,
            })
            .unwrap();
        let receipt = tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(system.observation().attached);
        let cutover = receipt.cutover_sample as usize;
        bus.wait_for_frames(cutover + 9_600).await;
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        let position = cutover + 4_800;
        assert!((samples[position * 2] - 0.5).abs() < 1.0e-6);
        assert!((samples[position * 2 + 1] - -0.1).abs() < 1.0e-6);
    }

    // ---- PR #477 review --------------------------------------------------

    fn microphone_switch(
        id: &str,
        target: &str,
    ) -> (
        crate::live_source_switch::SourceSwitchParams,
        Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
        Arc<AtomicBool>,
    ) {
        let mut initial = crate::live_source_switch::SourceSwitchCoordinator::default();
        initial.start(
            "test-session".into(),
            crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        initial.enable_microphone();
        let request = crate::live_source_switch::SourceSwitchParams {
            session_id: "test-session".into(),
            request_id: id.into(),
            expected_source_revision: initial.snapshot("test-session").unwrap().source_revision,
            kind: crate::live_source_switch::SourceKind::Microphone,
            device_id: Some(target.into()),
            protected_overlay_window_ids: vec![],
            camera: None,
        };
        initial.admit(&request).unwrap();
        let cancelled = initial.cancellation(&request).unwrap();
        (request, Arc::new(std::sync::Mutex::new(initial)), cancelled)
    }

    /// A microphone that starts capturing when it opens: a constant level in
    /// 480-frame packets, released in real time.
    async fn open_live_microphone(
        id: String,
        count: Arc<AtomicU64>,
        level: f32,
    ) -> anyhow::Result<ManagedProducer> {
        prepare_producer_with(
            move || {
                let origin = Instant::now();
                Ok(timed_source(
                    &id,
                    signal_packets(origin, 0, 480_000, 480, move |_| (level, level)),
                    None,
                ))
            },
            Arc::new(AtomicBool::new(false)),
            count,
            spawn_owner,
            |_| {},
            true,
        )
        .await
    }

    /// Finding 1: a positive microphone offset is a bus delay D, so a hot-swap
    /// candidate covers the cutover only after admission + D + playout. At
    /// +1000 ms (48 000 frames) every swap used to cancel at the 1 s deadline.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_microphone_hot_swap_commits_behind_a_one_second_microphone_bus_delay() {
        for delay in [0_u64, 48_000] {
            let epoch = Instant::now();
            let bus = start_bus(
                epoch,
                None,
                AudioProcessingSettings::default(),
                SessionAudioOptions {
                    playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                    microphone_delay_frames: delay,
                    ..SessionAudioOptions::default()
                },
            )
            .await;
            bus.wait_for_frames(4_800).await;
            let (request, coordinator, cancelled) =
                microphone_switch(&format!("swap-{delay}"), "microphone:coreaudio:7");
            let count = bus.session.handle.producer_count.clone();
            let admitted = Instant::now();
            let receipt = bus
                .session
                .switch_handle()
                .replace_with(request, coordinator, cancelled, move |id| {
                    open_live_microphone(id, count.clone(), 0.2)
                })
                .await
                .unwrap_or_else(|error| panic!("delay {delay}: the hot-swap failed: {error}"));
            let took = admitted.elapsed();
            let cutover = receipt.cutover_sample as usize;
            bus.wait_for_frames(cutover + 9_600).await;
            let (bytes, _) = bus.finish();
            let samples = decode(&bytes);
            assert!(
                samples[..cutover * 2].iter().all(|sample| *sample == 0.0),
                "delay {delay}: nothing before the cutover"
            );
            assert!(
                samples[(cutover + RAMP_FRAMES as usize) * 2..(cutover + 9_600) * 2]
                    .iter()
                    .all(|sample| (*sample - 0.2).abs() < 1.0e-6),
                "delay {delay}: the new microphone plays from the cutover"
            );
            if delay == 0 {
                assert!(
                    took < Duration::from_secs(1),
                    "delay 0 swaps as before: {took:?}"
                );
            }
        }
    }

    /// A reader 100 ms behind the bus that takes one chunk every 10 ms from a
    /// pipe that holds one: every chunk waits for it, so the bus takes in
    /// sound while it waits, in the pass that changes the microphone too.
    #[cfg(target_os = "linux")]
    fn spawn_reader_of_a_full_pipe(
        path: PathBuf,
        epoch: Instant,
    ) -> (
        thread::JoinHandle<Vec<u8>>,
        tokio::sync::watch::Receiver<usize>,
    ) {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let (progress_tx, progress_rx) = tokio::sync::watch::channel(0_usize);
        let reader = thread::spawn(move || {
            let mut file = std::fs::File::open(path).unwrap();
            // SAFETY: fcntl on a descriptor this thread owns.
            assert!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETPIPE_SZ, 4_096) } >= 0);
            let mut due = epoch + SYSTEM_AUDIO_PLAYOUT_DELAY + Duration::from_millis(100);
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; CHUNK_FRAMES * 8];
            loop {
                due += CHUNK_DURATION;
                thread::sleep(due.saturating_duration_since(Instant::now()));
                let mut filled = 0;
                while filled < chunk.len() {
                    match file.read(&mut chunk[filled..]).unwrap() {
                        0 => {
                            bytes.extend_from_slice(&chunk[..filled]);
                            return bytes;
                        }
                        count => filled += count,
                    }
                }
                bytes.extend_from_slice(&chunk);
                progress_tx.send_replace(bytes.len() / 8);
            }
        });
        (reader, progress_rx)
    }

    /// Changing from a microphone that reports a long latency to a normal one:
    /// the normal one must not inherit the other's delay, also when the output
    /// is blocked in the pass that changes them.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_normal_microphone_does_not_inherit_a_slow_ones_delay() {
        let level = |packet: usize| 0.1 + packet as f32 * 0.000_5;
        let epoch = Instant::now();
        let path =
            crate::audio::native_audio_fifo_path(&format!("mix-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let (reader, progress) = spawn_reader_of_a_full_pipe(path.clone(), epoch);
        let video_epoch = Arc::new(SessionEpoch::new());
        video_epoch.set(epoch).unwrap();
        let bus = Bus {
            session: attach_prepared_with(
                None,
                path,
                Some(video_epoch),
                AudioProcessingSettings::default(),
                crate::audio::NATIVE_AUDIO_SOURCE_STALL_TIMEOUT,
                SessionAudioOptions {
                    playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                    ..SessionAudioOptions::default()
                },
            ),
            reader,
            progress,
            reader_goes_on: Default::default(),
            observation: None,
        };
        bus.wait_for_frames(4_800).await;
        let mut heard = Vec::new();
        for round in 0..6 {
            let slow = round % 2 == 0;
            let (target, age_ms) = if slow {
                ("microphone:coreaudio:7", 210)
            } else {
                ("microphone:coreaudio:8", 15)
            };
            let (request, coordinator, cancelled) =
                microphone_switch(&format!("round-{round}"), target);
            let count = bus.session.handle.producer_count.clone();
            let opened = Arc::new(std::sync::Mutex::new(None));
            let opened_at = opened.clone();
            let receipt = bus
                .session
                .switch_handle()
                .replace_with(request, coordinator, cancelled, move |id| {
                    let opened_at = opened_at.clone();
                    prepare_producer_with(
                        move || {
                            // The change is asked for as the reader takes a chunk:
                            // half a chunk later the output blocks the bus again.
                            let origin = Instant::now() + Duration::from_millis(5);
                            *opened_at.lock().unwrap() = Some(origin);
                            let source = timed_source(
                                &id,
                                signal_packets(origin, 0, 480_000, 480, move |position| {
                                    (level(position / 480), level(position / 480))
                                }),
                                None,
                            );
                            source
                                .stats
                                .record_hand_over_age(Duration::from_millis(age_ms));
                            Ok(source)
                        },
                        Arc::new(AtomicBool::new(false)),
                        count.clone(),
                        spawn_owner,
                        |_| {},
                        true,
                    )
                })
                .await
                .unwrap_or_else(|error| panic!("round {round}: the change failed: {error}"));
            // Past what was queued when the change happened: the bus's wait of
            // 150 ms and the 80 ms the output is behind.
            let position = receipt.cutover_sample as usize + 24_000;
            bus.wait_for_frames(position + 480).await;
            let origin = opened.lock().unwrap().expect("opened");
            let offset = origin.duration_since(epoch).as_secs_f64() * 48_000.0;
            heard.push((slow, position, offset));
        }
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        for (slow, position, offset) in heard {
            let packet = ((samples[position * 2] - level(0)) / 0.000_5).round() as f64;
            let late_ms = (position as f64 - offset - packet * 480.0) / 48.0;
            // Where in its 10 ms packet the sample lies is not known.
            // The slow one is changed to at 75 ms, 10 of them for the change
            // itself, and glides back by those.
            let (least, most) = if slow { (65.0, 75.0) } else { (0.0, 0.0) };
            assert!(
                (least - 1.0..=most + 11.0).contains(&late_ms),
                "slow {slow}: {late_ms} ms late"
            );
        }
    }

    /// Holds a retired microphone's owner open, with its pool slot, until the
    /// test releases it.
    struct HeldClose {
        started: Option<tokio::sync::oneshot::Sender<()>>,
        release: mpsc::Receiver<()>,
        _source: Box<dyn Send>,
    }
    impl Drop for HeldClose {
        fn drop(&mut self) {
            if let Some(started) = self.started.take() {
                let _ = started.send(());
            }
            // A deterministic close barrier, with its own failure bound.
            let _ = self.release.recv_timeout(Duration::from_secs(30));
        }
    }

    /// A live microphone whose owner, once it closes, keeps its pool slot
    /// until the test sends on `release`; `started` fires when it begins.
    async fn open_held_close_microphone(
        id: String,
        count: Arc<AtomicU64>,
        started: tokio::sync::oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
        level: f32,
    ) -> anyhow::Result<ManagedProducer> {
        prepare_producer_with(
            move || {
                let mut source = timed_source(
                    &id,
                    signal_packets(Instant::now(), 0, 480_000, 480, move |_| (level, level)),
                    None,
                );
                let inner: Box<dyn Send> =
                    std::mem::replace(&mut source._owner, Box::new(()) as Box<dyn Send>);
                source._owner = Box::new(HeldClose {
                    started: Some(started),
                    release,
                    _source: inner,
                });
                Ok(source)
            },
            Arc::new(AtomicBool::new(false)),
            count,
            spawn_owner,
            |_| {},
            true,
        )
        .await
    }

    /// A live bus on which microphone A was replaced by B and A's owner is
    /// still closing (holding its pool slot) until `release` is sent. The pool
    /// is full: closing A and live B.
    async fn bus_with_replaced_microphone_closing() -> (Bus, AudioSwitchHandle, mpsc::Sender<()>) {
        let bus = start_bus(
            Instant::now(),
            None,
            AudioProcessingSettings::default(),
            SessionAudioOptions {
                playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                ..SessionAudioOptions::default()
            },
        )
        .await;
        bus.wait_for_frames(4_800).await;
        let handle = bus.session.switch_handle();
        let count = bus.session.handle.producer_count.clone();

        let (close_started_tx, close_started) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let held = std::sync::Mutex::new(Some((close_started_tx, release_rx)));
        let (request, coordinator, cancelled) = microphone_switch("a", "microphone:coreaudio:7");
        let open_count = count.clone();
        handle
            .replace_with(request, coordinator, cancelled, move |id| {
                let (started, release) = held.lock().unwrap().take().expect("A opens once");
                open_held_close_microphone(id, open_count.clone(), started, release, 0.1)
            })
            .await
            .expect("A commits");

        let (request, coordinator, cancelled) = microphone_switch("b", "microphone:coreaudio:8");
        let open_count = count.clone();
        handle
            .replace_with(request, coordinator, cancelled, move |id| {
                open_live_microphone(id, open_count.clone(), 0.2)
            })
            .await
            .expect("B commits");
        // B's commit retired A; A's owner is now closing and holds its slot.
        tokio::time::timeout(Duration::from_secs(5), close_started)
            .await
            .expect("A's owner started closing")
            .unwrap();
        assert_eq!(count.load(Ordering::Acquire), 2, "closing A and live B");
        (bus, handle, release_tx)
    }

    /// Switches to microphone C (level 0.3) on its own task. Each open
    /// attempt reports whether it found the pool full.
    fn spawn_switch_to_c(
        handle: &AudioSwitchHandle,
        count: Arc<AtomicU64>,
    ) -> (
        tokio::task::JoinHandle<anyhow::Result<AudioCommitReceipt>>,
        tokio::sync::mpsc::UnboundedReceiver<bool>,
    ) {
        let (attempt_tx, attempts) = tokio::sync::mpsc::unbounded_channel();
        let (request, coordinator, cancelled) = microphone_switch("c", "microphone:coreaudio:9");
        let handle = handle.clone();
        let task = tokio::spawn(async move {
            handle
                .replace_with(request, coordinator, cancelled, move |id| {
                    let count = count.clone();
                    let attempt_tx = attempt_tx.clone();
                    async move {
                        let opened = open_live_microphone(id, count, 0.3).await;
                        let busy = opened
                            .as_ref()
                            .err()
                            .is_some_and(|error| error.is::<ProducerPoolBusy>());
                        let _ = attempt_tx.send(busy);
                        opened
                    }
                })
                .await
        });
        (task, attempts)
    }

    /// A switch acknowledges at its commit, before the microphone it replaced
    /// has closed. A second switch to a third microphone in that window found
    /// both pool slots taken (the closing one and the live one) and failed
    /// with "still opening or closing" (CI run 47072393681). It now waits for
    /// the retired owner's completion receipt and opens once more.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_switch_right_after_a_switch_waits_for_the_replaced_microphone_to_close() {
        let (bus, handle, release_a) = bus_with_replaced_microphone_closing().await;
        let (switch_c, mut attempts) =
            spawn_switch_to_c(&handle, bus.session.handle.producer_count.clone());
        // C's first open ran while A still held its slot: the pool was full.
        let first_busy = tokio::time::timeout(Duration::from_secs(5), attempts.recv())
            .await
            .expect("C tried to open")
            .unwrap();
        assert!(first_busy, "C's first open finds the pool full");
        release_a.send(()).unwrap();

        let receipt = tokio::time::timeout(Duration::from_secs(10), switch_c)
            .await
            .expect("C finished")
            .unwrap()
            .unwrap_or_else(|error| panic!("C failed instead of waiting for A: {error}"));
        assert_eq!(receipt.device_id.as_deref(), Some("microphone:coreaudio:9"));
        assert_eq!(attempts.recv().await, Some(false), "C opened once A closed");
        let cutover = receipt.cutover_sample as usize;
        bus.wait_for_frames(cutover + 9_600).await;
        drop(handle);
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        assert!(
            samples[(cutover + RAMP_FRAMES as usize) * 2..(cutover + 9_600) * 2]
                .iter()
                .all(|sample| (*sample - 0.3).abs() < 1.0e-6),
            "C plays from its cutover"
        );
    }

    /// The wait for a retired microphone is bounded: if its owner never
    /// reports Closed, the switch fails in words at the 5 s deadline (never
    /// hangs), and the live microphone stays on air.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_switch_behind_a_retired_microphone_that_never_closes_fails_in_words_at_its_deadline()
    {
        let (bus, handle, release_a) = bus_with_replaced_microphone_closing().await;
        let started = Instant::now();
        let (switch_c, mut attempts) =
            spawn_switch_to_c(&handle, bus.session.handle.producer_count.clone());
        let error = tokio::time::timeout(Duration::from_secs(10), switch_c)
            .await
            .expect("the switch never hangs behind a stuck close")
            .unwrap()
            .expect_err("C cannot open while A never closes");
        let took = started.elapsed();
        assert!(
            error.to_string().contains("did not close within 5s"),
            "the failure names the stuck close: {error}"
        );
        assert!(
            took >= Duration::from_secs(5) && took < Duration::from_secs(8),
            "the switch gives up at its 5 s deadline: {took:?}"
        );
        assert_eq!(attempts.recv().await, Some(true), "one open, pool full");
        assert_eq!(attempts.recv().await, None, "no second open");
        assert_eq!(
            handle.shared.lock().unwrap().status.device_id.as_deref(),
            Some("microphone:coreaudio:8"),
            "B stays on air"
        );
        release_a.send(()).unwrap();
        drop(handle);
        let _ = bus.finish();
    }

    /// A cancelled switch's candidate closes on its own thread and holds its
    /// pool slot until then, like a replaced microphone. The next switch to a
    /// third microphone waits for its completion receipt instead of failing
    /// with "still opening or closing".
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_switch_right_after_a_cancelled_switch_waits_for_the_cancelled_microphone_to_close() {
        let bus = start_bus(
            Instant::now(),
            None,
            AudioProcessingSettings::default(),
            SessionAudioOptions {
                playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
                ..SessionAudioOptions::default()
            },
        )
        .await;
        bus.wait_for_frames(4_800).await;
        let handle = bus.session.switch_handle();
        let count = bus.session.handle.producer_count.clone();

        let (request, coordinator, cancelled) = microphone_switch("a", "microphone:coreaudio:7");
        let open_count = count.clone();
        handle
            .replace_with(request, coordinator, cancelled, move |id| {
                open_live_microphone(id, open_count.clone(), 0.1)
            })
            .await
            .expect("A commits");

        // X is prepared, then cancelled once the old route has ramped down.
        let (close_started_tx, close_started) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let held = std::sync::Mutex::new(Some((close_started_tx, release_rx)));
        let (request, coordinator, cancelled) = microphone_switch("x", "microphone:coreaudio:8");
        let cancel = cancelled.clone();
        bus.session.handle.shared.lock().unwrap().after_ramp = Some(Arc::new(move |_| {
            cancel.store(true, Ordering::Release);
        }));
        let open_count = count.clone();
        handle
            .replace_with(request, coordinator, cancelled, move |id| {
                let (started, release) = held.lock().unwrap().take().expect("X opens once");
                open_held_close_microphone(id, open_count.clone(), started, release, 0.2)
            })
            .await
            .expect_err("X is cancelled before its cutover");
        bus.session.handle.shared.lock().unwrap().after_ramp = None;
        // X's owner is now closing and holds its slot beside live A.
        tokio::time::timeout(Duration::from_secs(5), close_started)
            .await
            .expect("X's owner started closing")
            .unwrap();
        assert_eq!(count.load(Ordering::Acquire), 2, "live A and closing X");
        assert_eq!(
            handle.shared.lock().unwrap().status.device_id.as_deref(),
            Some("microphone:coreaudio:7"),
            "A stays on air"
        );

        let (switch_c, mut attempts) = spawn_switch_to_c(&handle, count.clone());
        let first_busy = tokio::time::timeout(Duration::from_secs(5), attempts.recv())
            .await
            .expect("C tried to open")
            .unwrap();
        assert!(first_busy, "C's first open finds the pool full");
        release_tx.send(()).unwrap();
        let receipt = tokio::time::timeout(Duration::from_secs(10), switch_c)
            .await
            .expect("C finished")
            .unwrap()
            .unwrap_or_else(|error| panic!("C failed instead of waiting for X: {error}"));
        assert_eq!(receipt.device_id.as_deref(), Some("microphone:coreaudio:9"));
        assert_eq!(attempts.recv().await, Some(false), "C opened once X closed");
        drop(handle);
        let _ = bus.finish();
    }

    /// Finding 3: a system-audio start may take its 12 s start budget plus a
    /// 3 s stop, far past the microphone's 5 s open budget.
    /// macOS only: it is the one platform in this build that opens a system
    /// source, and elsewhere the microphone budget can equal the system one
    /// (Windows allows 15 s), so the premise does not hold.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_system_audio_start_gets_its_own_open_budget() {
        assert!(
            SourceRole::System.open_budget()
                >= crate::system_audio_capture::SYSTEM_AUDIO_START_BUDGET
                    + crate::system_audio_capture::SYSTEM_AUDIO_STOP_BUDGET
        );
        assert_eq!(SourceRole::Microphone.open_budget(), MICROPHONE_OPEN_BUDGET);
        let count = Arc::new(AtomicU64::new(0));
        let producer = prepare_system_audio_in(
            || {
                // A slow first startCapture: past the microphone budget.
                thread::sleep(MICROPHONE_OPEN_BUDGET + Duration::from_millis(500));
                let (frames, receiver) = mpsc::channel::<AudioFrame>();
                Ok(ProducerSource::system(
                    "system-audio:default".into(),
                    "System audio".into(),
                    receiver,
                    Arc::new(AudioCaptureStats::default()),
                    quiet_failure(),
                    Box::new(frames),
                ))
            },
            Arc::new(AtomicBool::new(false)),
            count.clone(),
        )
        .await
        .expect("a slow system audio start is not unavailable");
        assert_eq!(count.load(Ordering::Acquire), 1);
        drop(producer);
        wait_until(
            || count.load(Ordering::Acquire) == 0,
            "system capture close",
        )
        .await;
    }

    /// Finding 4: the bus cursor trails the wall clock by the playout delay;
    /// a stop must still write the captured audio up to the stop instant.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_writes_real_microphone_audio_up_to_the_stop_instant() {
        for playout_delay in [PLAYOUT_DELAY, SYSTEM_AUDIO_PLAYOUT_DELAY] {
            let epoch = Instant::now() + Duration::from_millis(100);
            let microphone = signal_packets(epoch, 0, 480_000, 512, |_| (0.2, 0.2));
            let bus = start_bus(
                epoch,
                Some(microphone),
                AudioProcessingSettings::default(),
                SessionAudioOptions {
                    playout_delay,
                    ..SessionAudioOptions::default()
                },
            )
            .await;
            bus.wait_for_frames(24_000).await;
            let stopped = Instant::now();
            let (bytes, status) = bus.finish();
            let drained = stopped.elapsed();
            let samples = decode(&bytes);
            let stop_sample =
                (stopped.duration_since(epoch).as_nanos() * 48_000 / 1_000_000_000) as usize;
            let written = samples.len() / 2;
            assert!(
                written >= stop_sample,
                "{playout_delay:?}: the bus wrote {written} frames, the stop was at {stop_sample}"
            );
            let tail = (stop_sample - 24_000)..stop_sample;
            assert!(
                samples[tail.start * 2..tail.end * 2]
                    .iter()
                    .all(|sample| (*sample - 0.2).abs() < 1.0e-6),
                "{playout_delay:?}: real microphone samples up to the stop ({:?})",
                status.counters
            );
            assert!(
                drained < playout_delay + STOP_DRAIN_MARGIN + Duration::from_millis(250),
                "{playout_delay:?}: the drain is bounded ({drained:?})"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn source_iso_stop_flushes_delayed_system_without_future_microphone() {
        let epoch = Instant::now() + Duration::from_millis(100);
        let bus = start_bus(
            epoch,
            Some(signal_packets(epoch, 0, 480_000, 480, |_| (0.2, 0.2))),
            AudioProcessingSettings::default(),
            SessionAudioOptions {
                system_delay_frames: 48_000,
                system_gain_db: 0.0,
                echo_guard: false,
                ..system_options()
            },
        )
        .await;
        bus.session
            .set_source_taps(Arc::new(crate::source_audio_tap::SourceAudioTaps::default()));
        let system = bus.session.system_audio();
        let source = prepare_system(
            &system,
            signal_packets(epoch, 0, 480_000, 480, |_| (0.3, 0.3)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(source).await.unwrap();
        bus.wait_for_frames(72_000).await;
        let stopped = Instant::now();
        let source_end = (stopped.duration_since(epoch).as_secs_f64() * 48_000.0) as usize;
        let (bytes, _) = bus.finish();
        assert!(
            stopped.elapsed() < Duration::from_millis(500),
            "buffered tail flush must not await one second of future capture"
        );
        let samples = decode(&bytes);
        assert!(
            samples.len() / 2 >= source_end + 48_000,
            "residual trim requires another second of raw bus samples"
        );
        let tail = &samples[(source_end + 960) * 2..(source_end + 48_000 - 960) * 2];
        assert!(
            tail.iter().all(|sample| (*sample - 0.3).abs() < 0.0001),
            "already captured delayed system survives, post-Stop microphone stays silent"
        );
    }

    /// The delayed tail survives a reader (or a machine) that stalls past the
    /// usual drain deadline right at Stop. A busy macOS runner did that and the
    /// bus gave up with a second of captured system audio still in hand.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn source_iso_stop_keeps_the_delayed_system_through_a_stall_at_stop() {
        const STOP_AT: usize = 72_000;
        let stall = Duration::from_millis(400);
        assert!(stall > SYSTEM_AUDIO_PLAYOUT_DELAY + STOP_DRAIN_MARGIN);
        let epoch = Instant::now() + Duration::from_millis(100);
        let bus = start_bus_with_stall(
            epoch,
            Some(signal_packets(epoch, 0, 480_000, 480, |_| (0.2, 0.2))),
            AudioProcessingSettings::default(),
            SessionAudioOptions {
                system_delay_frames: 48_000,
                system_gain_db: 0.0,
                echo_guard: false,
                ..system_options()
            },
            Some((STOP_AT, stall)),
        )
        .await;
        bus.session
            .set_source_taps(Arc::new(crate::source_audio_tap::SourceAudioTaps::default()));
        let system = bus.session.system_audio();
        let source = prepare_system(
            &system,
            signal_packets(epoch, 0, 480_000, 480, |_| (0.3, 0.3)),
            quiet_failure(),
        )
        .await;
        bus.session.attach_system(source).await.unwrap();
        bus.wait_for_frames(STOP_AT).await;
        let source_end = (epoch.elapsed().as_secs_f64() * 48_000.0) as usize;
        let (bytes, _) = bus.finish();
        let samples = decode(&bytes);
        assert!(
            samples.len() / 2 >= source_end + 48_000,
            "the whole delayed tail is written: {} of {} frames",
            samples.len() / 2,
            source_end + 48_000
        );
        let tail = &samples[(source_end + 960) * 2..(source_end + 48_000 - 960) * 2];
        assert!(
            tail.iter().all(|sample| (*sample - 0.3).abs() < 0.0001),
            "and it is the captured system audio"
        );
    }

    /// Every sample names its place, and none is silent.
    fn placed_microphone(position: usize) -> (f32, f32) {
        let value = 0.1 + 0.2 * (position % 997) as f32 / 997.0;
        (value, value)
    }

    fn placed_system(position: usize) -> (f32, f32) {
        let value = 0.1 + 0.3 * (position % 1_009) as f32 / 1_009.0;
        (value, value)
    }

    /// How far the mix of these tests runs behind the sources. A busy test
    /// machine can hold a source back for more than the app's 150 ms, and what
    /// comes later than this is silent in every file.
    const SEPARATE_FILES_DELAY: Duration = Duration::from_millis(500);
    const SEPARATE_FILES_DELAY_FRAMES: usize = 24_000;

    /// A Stop 40 ms before the main FFmpeg takes that sample and leaves, with
    /// the mix's whole delay still to come.
    fn stop_before_the_reader_leaves_at(sample: usize) -> Duration {
        let stop_sample = sample + SEPARATE_FILES_DELAY_FRAMES - 1_920;
        Duration::from_micros(stop_sample as u64 * 1_000_000 / 48_000)
    }

    /// A session with one Camera and one Screen file, each read to its end.
    struct SeparateFilesBus {
        bus: Bus,
        taps: Arc<crate::source_audio_tap::SourceAudioTaps>,
        camera: thread::JoinHandle<Vec<u8>>,
        screen: thread::JoinHandle<Vec<u8>>,
        epoch: Instant,
    }

    /// What each file got.
    struct SeparateFiles {
        main: Vec<f32>,
        camera: Vec<f32>,
        screen: Vec<f32>,
        taps: Arc<crate::source_audio_tap::SourceAudioTaps>,
        /// When the bus had been asked to stop.
        asked: Instant,
        /// From Stop until the bus was gone.
        took: Duration,
        /// When the first and the second source had handed over the sound of the
        /// traced window.
        delivered: Option<(Instant, Instant)>,
        /// When the mix went on without the main recording.
        main_left: Option<Instant>,
    }

    impl SeparateFilesBus {
        async fn start(packet_frames: usize, reader_stall: (usize, Duration)) -> Self {
            let settings = AudioProcessingSettings::default();
            let delay = SEPARATE_FILES_DELAY;
            Self::start_with(
                settings,
                placed_microphone,
                packet_frames,
                reader_stall,
                delay,
            )
            .await
        }

        async fn start_with(
            settings: AudioProcessingSettings,
            microphone: impl Fn(usize) -> (f32, f32),
            packet_frames: usize,
            reader_stall: (usize, Duration),
            playout_delay: Duration,
        ) -> Self {
            Self::start_traced(
                settings,
                microphone,
                packet_frames,
                reader_stall,
                playout_delay,
                None,
            )
            .await
        }

        /// [`Self::start_with`], noting when the sound of `window` is handed over.
        async fn start_traced(
            settings: AudioProcessingSettings,
            microphone: impl Fn(usize) -> (f32, f32),
            packet_frames: usize,
            reader_stall: (usize, Duration),
            playout_delay: Duration,
            window: Option<(u64, u64)>,
        ) -> Self {
            use crate::source_audio_tap::{SourceAudioTap, SourceAudioTaps};
            // Before the start is set: computing a voice can take a second, and a
            // mix that starts later than that refuses what waits beyond its first
            // second.
            let sound: Vec<_> = (0..480_000).map(microphone).collect();
            let epoch = Instant::now() + Duration::from_millis(200);
            let packets = signal_packets(epoch, 0, sound.len(), packet_frames, |at| sound[at]);
            let observation = window.map(|(from, to)| {
                let mut observation = MixTestObservation::new(epoch, playout_delay);
                observation.trace = Some(MixWindowTrace::new(from, to));
                Arc::new(std::sync::Mutex::new(observation))
            });
            let bus = start_bus_observed(
                epoch,
                Some(packets),
                settings,
                SessionAudioOptions {
                    echo_guard: false,
                    playout_delay,
                    ..system_options()
                },
                Some(reader_stall),
                observation,
            )
            .await;
            let file = |name: &'static str| {
                let path = crate::audio::native_audio_fifo_path(&format!(
                    "rest-{name}-{}",
                    uuid::Uuid::new_v4()
                ));
                crate::fifo::create_audio(&path).unwrap();
                let tap = SourceAudioTap::spawn(path.clone(), name);
                (tap, spawn_fifo_reader(path).0)
            };
            let ((microphone, camera), (system, screen)) = (file("camera"), file("screen"));
            let taps = Arc::new(SourceAudioTaps {
                microphones: vec![microphone],
                system: Some(system),
            });
            bus.session.set_source_taps(taps.clone());
            let handle = bus.session.system_audio();
            let packets = signal_packets(epoch, 0, 480_000, packet_frames, placed_system);
            let source = prepare_system(&handle, packets, quiet_failure()).await;
            bus.session.attach_system(source).await.unwrap();
            Self {
                bus,
                taps,
                camera,
                screen,
                epoch,
            }
        }

        async fn until(&self, instant: Instant) {
            tokio::time::sleep(instant.saturating_duration_since(Instant::now())).await;
        }

        fn stop_at(self, stop: Instant) -> SeparateFiles {
            self.bus.session.request_stop_at(stop);
            let asked = Instant::now();
            drop(self.bus.session);
            let took = stop.elapsed();
            println!("the bus was gone {took:?} after Stop");
            assert!(self.taps.iter().all(|tap| tap.sound_ended()));
            self.taps.close_all();
            let observation = self.bus.observation.as_deref();
            let delivered = observation.and_then(delivered_by);
            let main_left = observation.and_then(|seen| seen.lock().unwrap().main_left);
            SeparateFiles {
                main: decode(&self.bus.reader.join().unwrap()),
                camera: decode(&self.camera.join().unwrap()),
                screen: decode(&self.screen.join().unwrap()),
                taps: self.taps,
                asked,
                took,
                delivered,
                main_left,
            }
        }
    }

    /// When the first and the second of the two sources had handed over the sound
    /// of the traced window. `None` when one never did.
    fn delivered_by(
        observation: &std::sync::Mutex<MixTestObservation>,
    ) -> Option<(Instant, Instant)> {
        let observation = observation.lock().unwrap();
        let trace = observation.trace.as_ref()?;
        let sent = |role| {
            let mut deliveries = trace.deliveries.iter();
            deliveries
                .rfind(|(position, record)| {
                    matches!(position, MixTracePosition::Intersecting) && record.role == role
                })
                .and_then(|(_, record)| record.post_send_us)
        };
        let at = |sent: u64| observation.epoch + Duration::from_micros(sent);
        let (microphone, system) = (at(sent(0)?), at(sent(1)?));
        Some((microphone.min(system), microphone.max(system)))
    }

    impl SeparateFiles {
        fn assert_whole(&self, end: usize) {
            self.whole(end)
                .unwrap_or_else(|missing| panic!("{missing}"));
        }

        /// Past the system slot's start, every sample up to `end` is its own.
        fn whole(&self, end: usize) -> Result<(), String> {
            type Placed = fn(usize) -> (f32, f32);
            let files: [(&str, &[f32], Placed); 2] = [
                ("Camera", &self.camera, placed_microphone),
                ("Screen", &self.screen, placed_system),
            ];
            for (name, samples, placed) in files {
                if samples.len() / 2 < end {
                    return Err(format!("{name} ends at {} of {end}", samples.len() / 2));
                }
                for position in 36_000..end {
                    let (got, wanted) = (samples[position * 2], placed(position).0);
                    let same = (got - wanted).abs() < 1.0e-5;
                    if !same {
                        return Err(format!(
                            "{name} at {position} of {end}: {got}, not {wanted}"
                        ));
                    }
                }
            }
            Ok(())
        }
    }

    fn sample_at(epoch: Instant, at: Instant) -> usize {
        (at.duration_since(epoch).as_nanos() * 48_000 / 1_000_000_000) as usize
    }

    /// The main FFmpeg has its last picture's sound and leaves 20 ms after Stop.
    /// The buffer that covers Stop arrives 20 ms later still, 20 ms before the
    /// mix stops waiting for it. On a busy computer Stop itself can come after the
    /// main FFmpeg left, which rightly ends the mix. The sound can come too late
    /// and be missing, or the mix can see only after it that the main FFmpeg left.
    /// Such a run shows nothing, so it is made again, never passed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_separate_files_get_the_sound_up_to_stop_when_the_main_recording_leaves_first() {
        const PACKET: usize = 2_400;
        const ATTEMPTS: usize = 10;
        const LEAVES_AFTER: Duration = Duration::from_millis(20);
        let stop_sample = 40 * PACKET + 480;
        let left_at = stop_sample + 960 - SEPARATE_FILES_DELAY_FRAMES;
        for attempt in 1..=ATTEMPTS {
            let run = SeparateFilesBus::start_traced(
                AudioProcessingSettings::default(),
                placed_microphone,
                PACKET,
                (left_at, Duration::MAX),
                SEPARATE_FILES_DELAY,
                Some((stop_sample as u64 - 480, stop_sample as u64)),
            )
            .await;
            let stop = run.epoch + Duration::from_micros(stop_sample as u64 * 1_000_000 / 48_000);
            run.until(stop).await;
            let written = run.bus.session.switch_handle();
            let files = run.stop_at(stop);
            if files.asked >= stop + LEAVES_AFTER {
                let late = files.asked.duration_since(stop);
                println!("attempt {attempt} shows nothing: Stop came {late:?} late");
                continue;
            }
            // Whenever the sound came: the mix must not give up on it sooner.
            assert!(files.took >= STOP_DRAIN_ARRIVAL, "{:?}", files.took);
            let (first, last) = files.delivered.unzip();
            let left = files.main_left;
            let after_stop = |at: Option<Instant>| at.map(|at| at.duration_since(stop));
            println!(
                "attempt {attempt}: main recording gone {:?} after Stop, sound handed over {:?} and {:?}",
                after_stop(left),
                after_stop(first),
                after_stop(last)
            );
            if let Err(missing) = files.whole(stop_sample) {
                let in_time = last.is_some_and(|at| at < stop + STOP_DRAIN_ARRIVAL);
                assert!(!in_time, "{missing}");
                println!("shows nothing: the sound came late, {missing}");
                continue;
            }
            if left.is_none() || first <= left {
                println!("shows nothing: the sound came before the main recording was gone");
                continue;
            }
            assert!(
                files.main.len() / 2 < stop_sample,
                "the main file ended before the mix reached Stop: {}",
                files.main.len() / 2
            );
            assert!(
                files.took < Duration::from_millis(400),
                "the rest is rendered, not played: {:?}",
                files.took
            );
            for tap in files.taps.iter() {
                assert_eq!(tap.missing_at_end(stop_sample as u64).frames(), 0);
            }
            // Nothing after the main file's end counts as written to it.
            let status = written.shared.lock().unwrap().status.clone();
            assert!(
                (status.sample_cursor as usize) < stop_sample,
                "{}",
                status.sample_cursor
            );
            return;
        }
        panic!("{ATTEMPTS} attempts on this computer showed nothing");
    }

    /// The main FFmpeg takes no sound when Stop comes, so the mix runs out of
    /// its time for it. The chunk that waited goes to the separate files whole.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_separate_files_get_the_sound_up_to_stop_when_the_main_recording_takes_none() {
        const STALLS_AT: usize = 72_000;
        // Linux gives the main file 15 s more when the mix is a quarter second
        // behind at Stop, so there the mix runs as close as in the app.
        let delay = if OUTPUT_BACKLOG_FRAMES == 0 {
            SEPARATE_FILES_DELAY
        } else {
            SYSTEM_AUDIO_PLAYOUT_DELAY
        };
        let run = SeparateFilesBus::start_with(
            AudioProcessingSettings::default(),
            placed_microphone,
            480,
            (STALLS_AT, Duration::from_secs(2)),
            delay,
        )
        .await;
        run.bus.wait_for_frames(STALLS_AT).await;
        run.until(Instant::now() + Duration::from_millis(20)).await;
        let stop = Instant::now();
        let stop_sample = sample_at(run.epoch, stop);
        let files = run.stop_at(stop);
        files.assert_whole(stop_sample);
        assert!(files.main.len() / 2 < stop_sample, "{:?}", files.took);
        assert!(
            files.took < delay + STOP_DRAIN_MARGIN + SEPARATE_REST_MAX,
            "{:?}",
            files.took
        );
        // What the main file got is what it always got.
        for position in 36_000..files.main.len() / 2 {
            let wanted = placed_microphone(position).0 + placed_system(position).0;
            assert!((files.main[position * 2] - wanted).abs() < 1.0e-5);
        }
    }

    /// The same with noise reduction on: the chunk the main file no longer takes
    /// has already gone through the filter, which must not hear it twice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_rest_for_the_separate_files_is_noise_reduced_only_once() {
        const LEFT_AT: usize = 72_000;
        // Speech enough for the filter to let it through: a pitch that glides and
        // three resonances, two of which move as between two vowels.
        let voice = |position: usize| {
            const TURN: f32 = std::f32::consts::TAU;
            let seconds = position as f32 / 48_000.0;
            let pitch = TURN * 140.0 * seconds + 6.0 * (TURN * 3.0 * seconds).sin();
            let vowel = 0.5 + 0.5 * (TURN * 2.5 * seconds).sin();
            let resonances = [
                (300.0 + 500.0 * vowel, 90.0),
                (2_200.0 - 1_000.0 * vowel, 140.0),
                (2_700.0, 200.0),
            ];
            let tone: f32 = (1..=28)
                .map(|harmonic| {
                    let harmonic = harmonic as f32;
                    let gain: f32 = resonances
                        .iter()
                        .map(|(center, width)| {
                            1.0 / (1.0 + ((140.0 * harmonic - center) / width).powi(2))
                        })
                        .sum();
                    (pitch * harmonic).sin() * (gain + 0.02) / harmonic.sqrt()
                })
                .sum();
            let value = 0.12 * tone * (0.6 + 0.4 * (TURN * 4.0 * seconds).sin());
            (value, value)
        };
        let run = SeparateFilesBus::start_with(
            AudioProcessingSettings {
                noise_suppression: crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
                ..AudioProcessingSettings::default()
            },
            voice,
            480,
            (LEFT_AT, Duration::MAX),
            SEPARATE_FILES_DELAY,
        )
        .await;
        let stop = run.epoch + stop_before_the_reader_leaves_at(LEFT_AT);
        run.until(stop).await;
        let stop_sample = sample_at(run.epoch, stop);
        let files = run.stop_at(stop);
        assert!(files.main.len() / 2 < stop_sample, "{:?}", files.took);
        // The filter alone over the same sound. It answers 960 samples late.
        let mut filter = crate::microphone_denoise::RnnoiseProcessor::new();
        let mut wanted = Vec::new();
        for start in (0..stop_sample + 960).step_by(480) {
            let input = std::array::from_fn(|offset| match start + offset {
                position if position < stop_sample => voice(position).0,
                _ => 0.0,
            });
            wanted.extend(filter.process_frame(&input).unwrap());
        }
        let wanted = &wanted[960..];
        // The last 20 ms look ahead of Stop, whose exact sample may round.
        let compared = 36_000..stop_sample - 1_440;
        assert!(compared.end > files.main.len() / 2, "the rest is in it");
        for position in compared {
            let (got, wanted) = (files.camera[position * 2], wanted[position]);
            assert!(
                (got - wanted).abs() < 1.0e-4,
                "at {position} of {stop_sample}, main ends at {}: {got}, not {wanted}",
                files.main.len() / 2
            );
        }
        let heard = &wanted[files.main.len() / 2..stop_sample - 1_440];
        assert!(
            heard.iter().any(|sample| sample.abs() > 0.01),
            "the filter lets this voice through"
        );
    }

    /// The first look of a mix that begins `late_ms` after the recording's
    /// start, up to where it renders its first chunk. Both sources have
    /// captured since `first`, a sample of the recording.
    fn first_look(
        late_ms: u64,
        first: usize,
        packet_frames: usize,
        microphone_delay: u64,
    ) -> (AudioTimeline, SourceSlot, OutputStall) {
        let frames = late_ms as usize * 48 - first;
        let now = Instant::now();
        let epoch = now - Duration::from_millis(late_ms);
        let wall_cursor = wall_cursor_at(now, epoch, SYSTEM_AUDIO_PLAYOUT_DELAY);
        let mut stall = OutputStall::begin(now, wall_cursor);
        let placement = Placement {
            epoch,
            playout_delay: SYSTEM_AUDIO_PLAYOUT_DELAY,
            output_behind: stall.output_behind(now),
            backlog_frames: stall.backlog_frames(),
            late_start: stall.late_start,
        };
        let (sender, receiver) = mpsc::channel();
        for packet in signal_packets(epoch, first, frames, packet_frames, placed_microphone) {
            sender.send(packet).unwrap();
        }
        let mut microphone = AudioTimeline::new();
        ingest_pending(
            &mut EarlySound::default(),
            &receiver,
            &mut microphone,
            &mut None,
            0,
            placement,
            &super::tests::unmuted(),
            || microphone_delay,
            &AudioCaptureStats::default(),
            &AudioCaptureStats::default(),
            &mut SourceActivity::new(now),
        );
        let (mut slot, sender, _failure) = test_slot(0);
        slot.output_behind = placement.output_behind;
        slot.backlog_frames = placement.backlog_frames;
        slot.late_start = placement.late_start;
        for packet in signal_packets(epoch, first, frames, packet_frames, placed_system) {
            sender.send(packet).unwrap();
        }
        assert_eq!(slot.ingest_at(epoch, now), None);
        assert_eq!(stall.observe(now, wall_cursor, BusWritten::default()), None);
        let floor = stall.stale_floor(wall_cursor);
        microphone.discard_before(floor);
        slot.timeline.discard_before(floor);
        (microphone, slot, stall)
    }

    /// W242: a mix that begins late finds everything since the start waiting,
    /// for the microphone and for a system source that was there before it.
    /// Its first look refused what lay more than a second past the cursor, and
    /// with no backlog (macOS, Windows) dropped the oldest part as stale.
    #[test]
    fn the_first_look_of_a_late_mix_places_every_sample_since_the_start() {
        for (late_ms, packet_frames, delay) in [
            (300, 480, 0),
            (1_300, 480, 0),
            (1_300, 2_400, 0),
            // A microphone that reports a long delay is placed later still.
            (1_300, 480, 355 * 48),
            (1_500, 960, 355 * 48),
        ] {
            let captured = late_ms as usize * 48;
            let (mut microphone, mut slot, _) = first_look(late_ms, 0, packet_frames, delay as u64);
            type Placed = fn(usize) -> (f32, f32);
            let sources: [(&str, &mut AudioTimeline, usize, Placed); 2] = [
                ("microphone", &mut microphone, delay, placed_microphone),
                ("system", &mut slot.timeline, 0, placed_system),
            ];
            for (name, timeline, delay, placed) in sources {
                assert_eq!(output_stall_losses(&timeline.losses()), 0, "{name}");
                let mut samples = Vec::new();
                while timeline.cursor() < (captured + delay) as u64 {
                    samples.extend(timeline.render_chunk());
                }
                let wrong: Vec<_> = (0..captured + delay)
                    .filter(|position| {
                        let wanted = position
                            .checked_sub(delay)
                            .map_or(0.0, |position| placed(position).0);
                        (samples[position * 2] - wanted).abs() >= 1.0e-5
                    })
                    .collect();
                assert!(
                    wrong.is_empty(),
                    "{name}, {late_ms} ms late, {delay} samples of delay: {} wrong, {:?} to {:?}",
                    wrong.len(),
                    wrong.first(),
                    wrong.last()
                );
            }
        }
    }

    /// W242: later than two seconds the oldest sound is stale, and later than
    /// three there is no room for the newest. Exactly what is lost is said once
    /// the mix has caught up, and a source that was quiet has lost nothing.
    #[test]
    fn a_start_too_late_for_all_the_sound_says_what_is_missing() {
        let caught_up = |stall: &mut OutputStall, microphone: &AudioTimeline, slot: &SourceSlot| {
            let written = BusWritten::so_far(microphone, Some(slot), RetiredSystem::default());
            let missing = stall.sound_missing(written).most();
            let now = Instant::now();
            let report = stall.observe(now, 480, written).expect("a report");
            assert_eq!(stall.sound_missing(written).most(), missing);
            (report, missing)
        };
        for (late_ms, least_lost) in [(2_500, 23_520), (4_000, 95_000)] {
            let (mut microphone, mut slot, mut stall) = first_look(late_ms, 0, 480, 0);
            let mut each = Vec::new();
            for timeline in [&mut microphone, &mut slot.timeline] {
                while timeline.cursor() < late_ms * 48 {
                    timeline.render_chunk();
                }
                let lost = timeline.losses().began_late;
                assert_eq!(lost, timeline.counters().generated_frames, "{late_ms}");
                assert!(lost >= least_lost, "{late_ms}: {lost}");
                each.push(lost);
            }
            let (report, missing) = caught_up(&mut stall, &microphone, &slot);
            assert_eq!(missing, each[0].max(each[1]));
            assert_eq!(report.lost_ms, (each[0] + each[1]) / 48);
            assert!(report.mostly_unwatched());
        }
        // 1.3 s late, and both sources delivered their first sound at 1.1 s:
        // the silence before it is theirs.
        let (mut microphone, mut slot, mut stall) = first_look(1_300, 52_800, 480, 0);
        for timeline in [&mut microphone, &mut slot.timeline] {
            while timeline.cursor() < 1_300 * 48 {
                timeline.render_chunk();
            }
            assert_eq!(timeline.counters().generated_frames, 52_800);
        }
        let (report, missing) = caught_up(&mut stall, &microphone, &slot);
        assert_eq!((report.lost_ms, missing), (0, 0));
    }

    /// W242: the room a late start gets is bounded, never lets a source run
    /// ahead of the wall clock, and is gone once the mix has caught up.
    #[test]
    fn a_late_start_gets_no_more_room_than_it_needs() {
        let now = Instant::now();
        let packet = || signal_packets(now, 0, 480, 480, placed_microphone).remove(0);
        // Two seconds late at the first look, and 100 s: an old epoch.
        for (lag, excused) in [(LATE_START_FRAMES, true), (100 * 48_000, false)] {
            let stall = OutputStall::begin(now, lag);
            assert_eq!(stall.output_behind(now), excused, "{lag}");
            let mut timeline = AudioTimeline::new();
            let backlog = Backlog {
                wall_cursor: lag,
                frames: LATE_START_FRAMES,
            };
            let mut queued = 0;
            while timeline.push_outcome_at(0, queued, packet(), backlog) == PushOutcome::Placed {
                queued += 480;
            }
            assert_eq!(queued, MAX_BUFFERED_FRAMES + LATE_START_FRAMES, "{lag}");
        }
        let mut timeline = AudioTimeline::new();
        let backlog = Backlog {
            wall_cursor: 24_000,
            frames: LATE_START_FRAMES,
        };
        assert!(matches!(
            timeline.push_outcome_at(0, 24_000 + 48_000, packet(), backlog),
            PushOutcome::AheadOfCap { .. }
        ));
        let mut stall = OutputStall::begin(now, 62_400);
        assert!(stall.backlog_frames() >= LATE_START_FRAMES);
        stall.observe(now, 480, BusWritten::default());
        assert_eq!(stall.backlog_frames(), OUTPUT_BACKLOG_FRAMES);
        // A start on time never had it.
        let stall = OutputStall::begin(now, 0);
        assert_eq!(stall.backlog_frames(), OUTPUT_BACKLOG_FRAMES);
        assert!(!stall.output_behind(now));
    }

    #[test]
    fn early_sound_holds_no_more_than_two_seconds() {
        let now = Instant::now();
        let (sender, receiver) = mpsc::channel();
        // 3 s of capture, the last of it now. The recording started with it,
        // half a second into it, or 100 ms ago.
        let from = now - Duration::from_secs(3);
        for (started_ms, lost, kept) in [(0, 99 * 480, 201), (500, 49 * 480, 201), (2_900, 0, 10)] {
            let mut early = EarlySound::default();
            for packet in signal_packets(from, 0, 144_000, 480, placed_microphone) {
                sender.send(packet).unwrap();
            }
            early.keep(&receiver, now);
            assert_eq!(early.frames.len(), 201, "each no older than 2 s");
            let epoch = from + Duration::from_millis(started_ms);
            assert_eq!(early.start_at(epoch), lost, "{started_ms}");
            assert_eq!(early.frames.len(), kept, "{started_ms}");
        }
        // A clock that is wrong and never grows old.
        let mut early = EarlySound::default();
        let from = now + Duration::from_secs(3_600);
        for packet in signal_packets(from, 0, 3_000, 1, placed_microphone) {
            sender.send(packet).unwrap();
        }
        early.keep(&receiver, now);
        assert_eq!(early.frames.len(), EARLY_SOUND_PACKETS);
        assert_eq!(early.start_at(now), 0);
    }

    fn assert_mix(bytes: &[u8], positions: std::ops::Range<usize>, wanted: impl Fn(usize) -> f32) {
        let samples = decode(bytes);
        assert!(samples.len() / 2 >= positions.end, "{}", samples.len() / 2);
        let wrong: Vec<_> = positions
            .filter(|at| (samples[at * 2] - wanted(*at)).abs() >= 1.0e-5)
            .collect();
        assert!(
            wrong.is_empty(),
            "{} wrong, {:?} to {:?}",
            wrong.len(),
            wrong.first(),
            wrong.last()
        );
    }

    /// W242, the whole mix: it begins 1.3 s after the recording's start and
    /// writes every sample since, also when Stop comes while it catches up.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mix_that_begins_late_writes_the_sound_since_the_start() {
        const LATE: usize = 1_300 * 48;
        for stops_at_once in [false, true] {
            let epoch = Instant::now() - Duration::from_millis(1_300);
            let bus = start_bus(
                epoch,
                Some(signal_packets(epoch, 0, 192_000, 480, placed_microphone)),
                AudioProcessingSettings::default(),
                system_options(),
            )
            .await;
            let whole = if stops_at_once { LATE } else { LATE + 48_000 };
            bus.wait_for_frames(if stops_at_once { 480 } else { whole })
                .await;
            let observation = bus.session.observation(false);
            assert_eq!(observation.output_stalls, vec![], "nothing is missing");
            assert_eq!(observation.sound_missing_ms, None);
            let (bytes, _) = bus.finish();
            assert_mix(&bytes, 0..whole, |at| placed_microphone(at).0);
        }
    }

    /// W242: more than two seconds late, the oldest sound is stale, and more
    /// than three, the queue is full before the newest. What fits is written in
    /// its place, and the recording says how much is missing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mix_that_begins_too_late_says_how_much_sound_is_missing() {
        for (late_ms, least_lost_ms) in [(2_400, 350), (4_000, 1_900)] {
            let epoch = Instant::now() - Duration::from_millis(late_ms);
            let bus = start_bus(
                epoch,
                Some(signal_packets(epoch, 0, 288_000, 480, placed_microphone)),
                AudioProcessingSettings::default(),
                system_options(),
            )
            .await;
            let end = (late_ms as usize + 700) * 48;
            bus.wait_for_frames(end).await;
            let observation = bus.session.observation(false);
            let [stall] = &observation.output_stalls[..] else {
                panic!("one report: {:?}", observation.output_stalls);
            };
            assert!(stall.mostly_unwatched(), "{stall:?}");
            assert!(stall.lost_ms >= least_lost_ms, "{stall:?}");
            let (bytes, _) = bus.finish();
            let from = if late_ms < 3_000 {
                // Only the start is lost, no more of it than the report says.
                (stall.lost_ms as usize + 1) * 48
            } else {
                assert!(observation.sound_missing_ms >= Some(least_lost_ms));
                (late_ms as usize + 300) * 48
            };
            assert_mix(&bytes, from..end, |at| placed_microphone(at).0);
        }
    }

    /// W242: the mix runs from the beginning, but is told the start 1.3 s after
    /// the moment it names. What came meanwhile is in the recording, and what
    /// came before the start is not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_start_that_is_told_late_loses_no_sound() {
        const BEFORE: usize = 4_800;
        const COMPARED: usize = 96_000;
        for with_system in [false, true] {
            let opened = Instant::now() + Duration::from_millis(50);
            let epoch = opened + Duration::from_millis(100);
            let video_epoch = Arc::new(SessionEpoch::new());
            let bus = start_bus_untold(
                video_epoch.clone(),
                signal_packets(opened, 0, 192_000, 480, placed_microphone),
            )
            .await;
            if with_system {
                let handle = bus.session.system_audio();
                let packets = signal_packets(opened, 0, 192_000, 480, placed_system);
                let source = prepare_system(&handle, packets, quiet_failure()).await;
                bus.session.attach_system(source).await.unwrap();
            }
            let told = epoch + Duration::from_millis(1_300);
            tokio::time::sleep(told.saturating_duration_since(Instant::now())).await;
            video_epoch.set(epoch).unwrap();
            bus.wait_for_frames(COMPARED).await;
            let (bytes, _) = bus.finish();
            // System audio fades in over its first samples.
            let from = if with_system {
                usize::from(RAMP_FRAMES) + 1
            } else {
                0
            };
            assert_mix(&bytes, from..COMPARED, |at| {
                let system = if with_system {
                    placed_system(at + BEFORE).0
                } else {
                    0.0
                };
                placed_microphone(at + BEFORE).0 + system
            });
        }
    }

    /// Without a Stop the bus ends with the main FFmpeg, as it always did.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_main_recording_that_leaves_before_stop_still_ends_the_sound() {
        const LEFT_AT: usize = 48_000;
        let run = SeparateFilesBus::start(480, (LEFT_AT, Duration::MAX)).await;
        run.bus.wait_for_frames(LEFT_AT).await;
        let ended = run.taps.clone();
        wait_until(
            || ended.iter().all(|tap| tap.sound_ended()),
            "the bus to end",
        )
        .await;
        let offered = ended.microphones[0].offered_frames();
        assert!(offered < LEFT_AT as u64 + 24_000, "{offered}");
        let files = run.stop_at(Instant::now());
        assert_eq!(files.camera.len() as u64 / 2, offered);
    }

    /// The mix is more than a second behind at Stop. Linux keeps that sound for
    /// a reader that comes back; elsewhere the oldest is thrown away, as ever.
    /// Each file knows exactly how much of its sound is gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_file_knows_how_much_sound_a_mix_far_behind_at_stop_lost() {
        const STALLS_AT: usize = 48_000;
        let run = SeparateFilesBus::start(480, (STALLS_AT, Duration::from_millis(3_500))).await;
        run.bus.wait_for_frames(STALLS_AT).await;
        run.until(Instant::now() + Duration::from_millis(1_700))
            .await;
        let stop = Instant::now();
        let stop_sample = sample_at(run.epoch, stop);
        let files = run.stop_at(stop);
        let missing = files.taps.microphones[0].missing_at_end(stop_sample as u64);
        let silent = (36_000..stop_sample)
            .filter(|position| {
                files
                    .camera
                    .get(position * 2)
                    .is_none_or(|sample| *sample == 0.0)
            })
            .count() as u64;
        if OUTPUT_BACKLOG_FRAMES != 0 {
            assert_eq!((missing.frames(), silent), (0, 0));
        } else {
            assert!(silent > 0, "the mix was not far enough behind");
            assert!(
                missing.frames().abs_diff(silent) <= 960,
                "{missing:?}, silent {silent}"
            );
        }
    }

    /// The output takes nothing until the mix is 300 ms behind, less than it
    /// keeps sound for: every file has every sample in its place. The queue holds
    /// a second past the cursor, and the delay of these tests takes half of it: a
    /// mix that is further behind than the rest loses the newest sound on macOS
    /// and Windows, as it should.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_short_pause_of_the_output_loses_no_sound() {
        const PAUSES_AT: usize = 72_000;
        const END: usize = PAUSES_AT + 96_000;
        const BEHIND: usize = 14_400;
        const ROOM: usize = MAX_BUFFERED_FRAMES as usize - SEPARATE_FILES_DELAY_FRAMES;
        for attempt in 1..=5 {
            // The mix's own place ends the pause, not a time: a hosted Mac made
            // half a second of a 350 ms sleep. The reader's place says too much,
            // since a Mac's pipe takes another 170 ms from the mix.
            let pause = (PAUSES_AT, Duration::from_secs(20));
            let run = SeparateFilesBus::start(480, pause).await;
            // How far behind the mix was for certain in the pause, and how far it
            // can have been between two looks.
            let (mut behind, mut at_most, mut before) = (0, 0, 0);
            loop {
                let read = *run.bus.progress.borrow();
                let due = sample_at(run.epoch, Instant::now().max(run.epoch));
                let due = due.saturating_sub(SEPARATE_FILES_DELAY_FRAMES);
                let mixed = run.bus.session.status().sample_cursor as usize;
                at_most = due.saturating_sub(before).max(at_most);
                before = mixed;
                if read >= PAUSES_AT && behind < BEHIND {
                    behind = due.saturating_sub(mixed);
                    if behind >= BEHIND {
                        run.bus.reader_goes_on.store(true, Ordering::Release);
                    }
                }
                if read >= END {
                    break;
                }
                assert!(due < 480_000, "only {read} read, {behind} behind");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let files = run.stop_at(Instant::now());
            assert!(
                behind >= BEHIND,
                "the pause ended by itself, {behind} behind"
            );
            if OUTPUT_BACKLOG_FRAMES == 0 && at_most >= ROOM {
                println!("attempt {attempt} shows nothing: {behind} to {at_most} behind");
                continue;
            }
            let wrong = |samples: &[f32], expected: &dyn Fn(usize) -> f32| {
                let at = |position: &usize| (samples[position * 2] - expected(*position)).abs();
                (36_000..END)
                    .filter(|position| at(position) > 1.0e-4)
                    .count()
            };
            let microphone = |position| placed_microphone(position).0;
            let system = |position| placed_system(position).0;
            let both = |position| microphone(position) + system(position);
            assert_eq!(
                [
                    wrong(&files.main, &both),
                    wrong(&files.camera, &microphone),
                    wrong(&files.screen, &system),
                ],
                [0, 0, 0],
                "main, Camera and Screen, {behind} to {at_most} behind"
            );
            return;
        }
        panic!("five attempts showed nothing");
    }

    /// The backup's sound is silent for up to 15 s after a mute when its device
    /// had a gap. That is Videorc's silence, not the microphone's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sound_silenced_by_its_span_never_counts_as_a_silent_microphone() {
        for within in [true, false] {
            let epoch = Instant::now() + Duration::from_millis(100);
            // Without a span: a microphone that really is silent is reported.
            let sound = |_| if within { (0.5, 0.5) } else { (0.0, 0.0) };
            let mut packets = signal_packets(epoch, 0, 240_000, 480, sound);
            for packet in packets.iter_mut().filter(|_| within) {
                packet.captured_within = Some((epoch, packet.captured_at));
            }
            let settings = |muted| AudioProcessingSettings {
                muted,
                ..AudioProcessingSettings::default()
            };
            let bus = start_bus_observed(
                epoch,
                Some(packets),
                settings(true),
                SessionAudioOptions {
                    echo_guard: false,
                    ..system_options()
                },
                None,
                None,
            )
            .await;
            bus.wait_for_frames(9_600).await;
            bus.session.update_processing_settings(settings(false));
            bus.wait_for_frames(210_000).await;
            let events = bus.session.observation(false).silence_events;
            assert_eq!(events.len(), usize::from(!within), "span: {within}");
        }
    }

    /// Nothing the user muted, and nothing after a silent drain, gets into the
    /// separate files while only they still take sound.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_rest_for_the_separate_files_keeps_a_mute_and_a_silent_drain() {
        const LEFT_AT: usize = 72_000;
        for drained in [false, true] {
            let run = SeparateFilesBus::start(480, (LEFT_AT, Duration::MAX)).await;
            run.bus.wait_for_frames(LEFT_AT - 4_800).await;
            if drained {
                assert!(run.bus.session.request_silent_drain());
            } else {
                run.bus
                    .session
                    .update_processing_settings(AudioProcessingSettings {
                        muted: true,
                        ..AudioProcessingSettings::default()
                    });
            }
            let stop = run.epoch + stop_before_the_reader_leaves_at(LEFT_AT);
            run.until(stop).await;
            let stop_sample = sample_at(run.epoch, stop);
            let files = run.stop_at(stop);
            assert!(files.main.len() / 2 < stop_sample);
            let quiet = LEFT_AT..stop_sample;
            let heard = |samples: &[f32]| {
                samples[quiet.start * 2..quiet.end * 2]
                    .iter()
                    .filter(|sample| **sample != 0.0)
                    .count()
            };
            assert_eq!(heard(&files.camera), 0, "drained: {drained}");
            let system = heard(&files.screen);
            assert_eq!(system > 0, !drained, "drained: {drained}, {system}");
        }
    }

    /// A session with every place the microphone goes to at once: the main
    /// sound, which the recording, the streams and the clips share, the Camera
    /// file and the captions.
    struct MuteCase {
        /// How long the main FFmpeg takes no sound; the mutes fall in that time.
        pause: Duration,
        starts_muted: bool,
        /// Each mute: the time before it and its length, in ms.
        mutes: &'static [(u64, u64)],
        noise_suppression: crate::protocol::MicrophoneNoiseSuppression,
        microphone: fn(usize) -> (f32, f32),
    }

    /// What the files and the captions got of a session with mutes.
    struct MutedSound {
        /// From when to when it was muted.
        mutes: Vec<std::ops::Range<usize>>,
        places: [(&'static str, Vec<f32>); 3],
        screen: Vec<f32>,
        end: usize,
    }

    impl MuteCase {
        const PAUSE_AT: usize = 72_000;

        fn new(pause_ms: u64, mutes: &'static [(u64, u64)]) -> Self {
            Self {
                pause: Duration::from_millis(pause_ms),
                starts_muted: false,
                mutes,
                noise_suppression: Default::default(),
                microphone: placed_microphone,
            }
        }

        async fn run(self) -> MutedSound {
            let settings = |muted| AudioProcessingSettings {
                muted,
                noise_suppression: self.noise_suppression,
                ..AudioProcessingSettings::default()
            };
            let run = SeparateFilesBus::start_with(
                settings(self.starts_muted),
                self.microphone,
                480,
                (Self::PAUSE_AT, self.pause),
                SYSTEM_AUDIO_PLAYOUT_DELAY,
            )
            .await;
            let captions = Arc::new(std::sync::Mutex::new(Vec::<(u64, Vec<f32>)>::new()));
            let heard = captions.clone();
            let observer: CaptionObserver = Arc::new(move |frame: &AudioFrame| {
                let chunk = (frame.timestamp_micros, frame.samples.clone());
                heard.lock().unwrap().push(chunk);
            });
            let session = &run.bus.session;
            session.handle.shared.lock().unwrap().caption_observer = Some(observer);
            run.bus.wait_for_frames(Self::PAUSE_AT).await;
            // The pipe is full by now when the reader pauses.
            tokio::time::sleep(Duration::from_millis(250)).await;
            let mut from = self.starts_muted.then_some(0);
            let mut mutes = Vec::new();
            let mut written = 0;
            for (before, length) in self.mutes {
                // A session that starts muted has its first mute already.
                let on = from.take();
                if on.is_none() {
                    tokio::time::sleep(Duration::from_millis(*before)).await;
                    session.update_processing_settings(settings(true));
                }
                let on = on.unwrap_or_else(|| sample_at(run.epoch, Instant::now()) + 1);
                tokio::time::sleep(Duration::from_millis(*length)).await;
                written = *run.bus.progress.borrow();
                let off = sample_at(run.epoch, Instant::now());
                session.update_processing_settings(settings(false));
                mutes.push(on..off);
            }
            let last = mutes.last().unwrap().end;
            println!("muted {mutes:?}, {written} written at the end");
            if !self.pause.is_zero() {
                let waited = if self.starts_muted {
                    last
                } else {
                    mutes[0].start
                };
                assert!(written < waited, "the reader still paused: {written}");
            }
            // Well past the pause and the mix's delay.
            let end = last + 72_000;
            run.bus.wait_for_frames(end).await;
            let files = run.stop_at(Instant::now());
            // What the main sound has beside the system sound.
            let main = files.main.chunks_exact(2).enumerate();
            let main: Vec<f32> = main
                .map(|(at, frame)| frame[0] - files.screen.get(at * 2).unwrap_or(&0.0))
                .collect();
            let mut captioned = vec![0.0; main.len()];
            for (at_micros, samples) in captions.lock().unwrap().iter() {
                let at = (at_micros * 48 / 1_000) as usize;
                for (offset, frame) in samples.chunks_exact(2).enumerate() {
                    if let Some(sample) = captioned.get_mut(at + offset) {
                        *sample = frame[0];
                    }
                }
            }
            let camera = files.camera.chunks_exact(2).map(|frame| frame[0]).collect();
            MutedSound {
                mutes,
                places: [("main", main), ("Camera", camera), ("captions", captioned)],
                screen: files.screen,
                end,
            }
        }
    }

    impl MutedSound {
        /// Nothing captured during a mute is anywhere, the microphone is back
        /// after the last one, and the system sound never was muted.
        fn assert_silent_while_muted(&self) {
            let mut faults = Vec::new();
            for (name, samples) in &self.places {
                for mute in &self.mutes {
                    let heard = mute.clone().filter(|at| samples[*at].abs() > 1.0e-4);
                    let heard = heard.count();
                    if heard > 0 {
                        faults.push(format!("{name}: {heard} of {} frames", mute.len()));
                    }
                }
                // Its own sample at its own place, not merely some sound.
                let after = self.mutes.last().unwrap().end + 4_800..self.end - 4_800;
                let back =
                    after.filter(|at| (samples[*at] - placed_microphone(*at).0).abs() < 1.0e-4);
                let back = back.count();
                if back < 48_000 {
                    faults.push(format!("{name}: only {back} frames after the mute"));
                }
            }
            for mute in &self.mutes {
                let from = mute.start.max(36_000);
                let own = |at: &usize| (self.screen[at * 2] - placed_system(*at).0).abs() < 1.0e-4;
                let system = (from..mute.end).filter(own).count();
                if system * 10 < (mute.end - from) * 9 {
                    faults.push(format!("{system} system frames in {mute:?}"));
                }
            }
            assert!(faults.is_empty(), "{faults:#?}");
        }
    }

    /// A mute covers the microphone sound captured while it was on, whenever the
    /// mix gets to write it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mute_covers_the_sound_captured_while_it_was_on() {
        let sound = MuteCase::new(0, &[(0, 300)]).run().await;
        sound.assert_silent_while_muted();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mute_covers_its_sound_while_the_output_pauses() {
        let sound = MuteCase::new(800, &[(0, 300)]).run().await;
        sound.assert_silent_while_muted();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn short_mutes_in_a_row_each_cover_their_sound() {
        for pause in [0, 800] {
            let mutes = &[(0, 60), (70, 5), (70, 60), (70, 60)];
            let sound = MuteCase::new(pause, mutes).run().await;
            sound.assert_silent_while_muted();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_that_starts_muted_stays_silent_until_it_is_unmuted() {
        for pause in [0, 800] {
            let mut case = MuteCase::new(pause, &[(0, 300)]);
            case.starts_muted = true;
            case.run().await.assert_silent_while_muted();
        }
    }

    /// Noise reduction hears nothing of a mute either, so nothing of it is left
    /// in what it makes of the sound around it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn noise_reduction_leaves_nothing_of_a_muted_sound() {
        // Sound only from 1.75 s to 1.95 s, while the output pauses.
        let microphone = |position: usize| match position {
            84_000..93_600 => placed_microphone(position * 9),
            _ => (0.0, 0.0),
        };
        let mut case = MuteCase::new(800, &[(0, 300)]);
        case.starts_muted = true;
        case.noise_suppression = crate::protocol::MicrophoneNoiseSuppression::Rnnoise;
        case.microphone = microphone;
        let sound = case.run().await;
        assert!(sound.mutes[0].end > 93_600, "{:?}", sound.mutes);
        for (name, samples) in &sound.places {
            let loudest = samples[..sound.end]
                .iter()
                .fold(0.0_f32, |loudest, sample| loudest.max(sample.abs()));
            assert!(loudest < 1.0e-4, "{name}: {loudest}");
        }
    }

    #[test]
    fn a_timeline_counts_what_it_lost_of_the_sound_owed_at_stop() {
        let packet = |frames: usize| AudioFrame {
            timestamp_micros: 0,
            captured_within: None,
            captured_at: Instant::now(),
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples: vec![0.1; frames * 2],
        };
        let mut timeline = AudioTimeline::new();
        assert!(timeline.push(0, 0, packet(4_800)));
        timeline.discard_before(480);
        timeline.render_with_provenance();
        assert_eq!(timeline.lost_ahead.frames(), 480, "not passed yet");
        timeline.render_with_provenance();
        assert_eq!(timeline.lost_ahead.frames(), 0, "in the past at Stop");
        timeline.discard_before(1_920);
        assert_eq!(timeline.lost_ahead.frames(), 960, "still owed at Stop");
        timeline.stop_at(49_440);
        for _ in 0..4 {
            timeline.render_with_provenance();
        }
        assert_eq!(
            timeline.lost_ahead.frames(),
            960,
            "from now on it all counts"
        );
        timeline.cursor = 960;
        // Too far ahead of the cursor: the part before Stop is lost sound.
        assert!(!timeline.push(0, 48_720, packet(960)));
        assert_eq!(timeline.lost_ahead.frames(), 960 + 720);
        assert!(!timeline.push(0, 49_440, packet(960)));
        timeline.stop_at(u64::MAX);
        assert!(!timeline.push(0, 50_000, packet(960)));
        assert_eq!(
            timeline.lost_ahead.frames(),
            960 + 720,
            "nothing after the first Stop"
        );
    }

    #[test]
    fn a_stop_drain_targets_the_stop_instant_and_is_bounded() {
        let epoch = Instant::now();
        let stop_at = epoch + Duration::from_millis(1_000);
        let drain = StopDrain::new(stop_at, epoch, SYSTEM_AUDIO_PLAYOUT_DELAY);
        assert_eq!(drain.target, 48_000);
        assert_eq!(drain.flush_at, stop_at + STOP_DRAIN_ARRIVAL);
        assert_eq!(
            drain.deadline,
            stop_at + SYSTEM_AUDIO_PLAYOUT_DELAY + STOP_DRAIN_MARGIN
        );
        assert!(!drain.done(47_520, stop_at));
        assert!(drain.done(48_000, stop_at));
        assert!(drain.done(0, drain.deadline), "never past the deadline");
        let short = StopDrain::new(stop_at, epoch, PLAYOUT_DELAY);
        assert_eq!(
            short.flush_at,
            stop_at + PLAYOUT_DELAY,
            "never later than paced"
        );
        assert_eq!(StopDrain::new(epoch, stop_at, PLAYOUT_DELAY).target, 0);
    }

    /// The delayed tail of separate source recordings raises what the bus
    /// owes, so it raises the time to write it by the same span and no more.
    #[test]
    fn a_stop_drain_gets_the_time_its_delayed_tail_needs() {
        let epoch = Instant::now();
        let stop_at = epoch + Duration::from_millis(1_000);
        let usual = StopDrain::new(stop_at, epoch, SYSTEM_AUDIO_PLAYOUT_DELAY);
        let drain = usual.with_delayed_tail(48_000);
        assert_eq!(drain.target, 96_000);
        assert_eq!(drain.flush_at, usual.flush_at, "the tail is already here");
        assert_eq!(drain.deadline, usual.deadline + Duration::from_secs(1));
        assert!(
            !drain.done(95_520, usual.deadline),
            "a slow flush keeps the rest of the tail"
        );
        assert!(drain.done(96_000, stop_at), "and ends once it is written");
        assert!(drain.done(0, drain.deadline), "never past the deadline");
        assert_eq!(usual.with_delayed_tail(0), usual);
        assert_eq!(
            usual.with_delayed_tail(480_000).deadline,
            usual.deadline + STOP_DELAYED_TAIL_MAX,
            "a wider offset never holds Stop longer"
        );
    }

    /// Finding 5: the output device's clock can run PTS ahead of the host
    /// clock. Those buffers just arrived; they are fresh, and PTS places them.
    #[test]
    fn a_system_clock_running_ahead_of_arrival_is_still_mixed() {
        let epoch = Instant::now() - Duration::from_secs(5);
        let (mut slot, sender, _failure) = test_slot(0);
        slot.timeline.cursor = 48_000;
        // Ten 20 ms buffers stamped 40 to 220 ms after they arrive.
        for packet in signal_packets(epoch, 48_000, 9_600, 960, system_signal) {
            sender.send(packet).unwrap();
        }
        let arrived = epoch + Duration::from_millis(980);
        assert_eq!(slot.ingest_at(epoch, arrived), None);
        assert_eq!(slot.timeline.losses().discarded_stale, 0);
        slot.ramp.joined = true;
        slot.ramp.level = RAMP_FRAMES;
        let chunk = slot.render();
        assert!(chunk.captured.iter().all(|captured| *captured));
        let (left, right) = system_signal(48_000);
        assert_eq!(chunk.samples[..2], [left, right]);
    }

    #[test]
    fn system_buffers_that_cannot_be_placed_for_two_seconds_are_a_loss() {
        let epoch = Instant::now() - Duration::from_secs(20);
        let (mut slot, sender, _failure) = test_slot(0);
        let base = epoch + Duration::from_secs(1);
        let mut timestamp = 7_000_000_000_u64;
        // A buffer stamped `ahead` past its arrival.
        let mut feed = |slot: &mut SourceSlot, arrival: Instant, ahead: Duration| {
            let mut packet = signal_packets(epoch, 0, 960, 960, system_signal).remove(0);
            packet.timestamp_micros = timestamp;
            timestamp += 20_000;
            packet.captured_at = arrival + ahead;
            sender.send(packet).unwrap();
            slot.ingest_at(epoch, arrival)
        };
        let far = Duration::from_secs(5);
        // 1.5 s of buffers stamped 5 s ahead: unplaceable, not yet a loss.
        for index in 0..75_u64 {
            let arrival = base + Duration::from_millis(index * 20);
            assert_eq!(feed(&mut slot, arrival, far), None, "buffer {index}");
        }
        // One buffer that places resets the run.
        let good = base + Duration::from_millis(1_500);
        slot.timeline.cursor =
            (good.duration_since(epoch).as_nanos() * 48_000 / 1_000_000_000) as u64 - 4_800;
        assert_eq!(feed(&mut slot, good, Duration::ZERO), None);
        assert!(slot.timeline.counters.discarded_frames > 0);
        let restart = good + Duration::from_millis(20);
        for index in 0..100_u64 {
            let arrival = restart + Duration::from_millis(index * 20);
            assert_eq!(feed(&mut slot, arrival, far), None, "run 2, buffer {index}");
        }
        let reason = feed(&mut slot, restart + Duration::from_secs(2), far)
            .expect("2 s of unplaceable buffers is a loss");
        assert!(reason.contains("drifted out of range"), "{reason}");
        // Plan 076: the buffers kept arriving, so this is a placement loss,
        // reported once. The slot stays in the mix and re-anchors; it never
        // exits for it.
        assert!(slot.exit.is_none());
        assert!(slot.clock.is_none(), "re-anchored at the loss");
        assert_eq!(
            feed(&mut slot, restart + Duration::from_secs(3), far),
            None,
            "reported once, not sticky"
        );
        drop(sender);
        assert_eq!(
            slot.ingest_health_at(epoch, restart + Duration::from_secs(4)),
            SlotHealth::Stopped("System audio stopped delivering audio.".into()),
            "an ended stream still retires the slot"
        );
    }

    /// Finding 6: a closing system capture never holds up (or fails) the
    /// release a microphone retry waits on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_closing_system_capture_never_holds_up_a_microphone_release() {
        struct HeldOwner {
            closing: Option<tokio::sync::oneshot::Sender<()>>,
            release: mpsc::Receiver<()>,
        }
        impl Drop for HeldOwner {
            fn drop(&mut self) {
                if let Some(closing) = self.closing.take() {
                    let _ = closing.send(());
                }
                let _ = self.release.recv_timeout(Duration::from_secs(15));
            }
        }
        let count = Arc::new(AtomicU64::new(0));
        let (pcm_tx, pcm_rx) = mpsc::channel::<AudioFrame>();
        let (mic_closing_tx, mic_closing) = tokio::sync::oneshot::channel();
        let (mic_release, mic_release_rx) = mpsc::channel();
        let initial = prepare_producer_with(
            move || {
                Ok(ProducerSource {
                    device_id: "microphone:coreaudio:7".into(),
                    device_name: "A".into(),
                    receiver: pcm_rx,
                    stats: Arc::new(AudioCaptureStats::default()),
                    failure: None,
                    stderr_tail: None,
                    stop_cause: None,
                    _owner: Box::new(HeldOwner {
                        closing: Some(mic_closing_tx),
                        release: mic_release_rx,
                    }),
                    #[cfg(debug_assertions)]
                    caption_injector: None,
                })
            },
            Arc::new(AtomicBool::new(false)),
            count.clone(),
            spawn_owner,
            |_| {},
            false,
        )
        .await
        .unwrap();
        let path =
            crate::audio::native_audio_fifo_path(&format!("release-bus-{}", uuid::Uuid::new_v4()));
        crate::audio::create_native_audio_fifo(&path).unwrap();
        let (reader, progress) = spawn_fifo_reader(path.clone());
        let session = attach_prepared_with(
            Some(InitialAudioSource {
                source: InitialInput::Owned {
                    producer: initial,
                    count: count.clone(),
                },
            }),
            path,
            None,
            AudioProcessingSettings::default(),
            Duration::from_millis(200),
            system_options(),
        );
        let bus = Bus {
            session,
            reader,
            progress,
            reader_goes_on: Default::default(),
            observation: None,
        };
        bus.wait_for_frames(4_800).await;
        // A system capture whose close takes as long as the test says.
        let system = bus.session.system_audio();
        let (system_closing_tx, system_closing) = tokio::sync::oneshot::channel();
        let (system_release, system_release_rx) = mpsc::channel();
        let producer = system
            .prepare(
                move || {
                    let (frames, receiver) = mpsc::channel::<AudioFrame>();
                    Ok(ProducerSource::system(
                        "system-audio:default".into(),
                        "System audio".into(),
                        receiver,
                        Arc::new(AudioCaptureStats::default()),
                        quiet_failure(),
                        Box::new((
                            frames,
                            HeldOwner {
                                closing: Some(system_closing_tx),
                                release: system_release_rx,
                            },
                        )),
                    ))
                },
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap();
        bus.session.attach_system(producer).await.unwrap();
        bus.session.detach_system().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), system_closing)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            system.owned_producer_count(),
            1,
            "the system capture is still closing"
        );
        // The microphone is lost; its owner then blocks inside its close.
        drop(pcm_tx);
        tokio::time::timeout(Duration::from_secs(2), mic_closing)
            .await
            .unwrap()
            .unwrap();
        let (request, coordinator, cancelled) = {
            let (request, coordinator, cancelled) =
                microphone_switch("retry", "microphone:coreaudio:7");
            let mut coord = coordinator.lock().unwrap();
            coord.stop("test-session");
            coord.start(
                "test-session".into(),
                crate::protocol::SourceSelection {
                    cameras: Vec::new(),
                    microphone_id: request.device_id.clone(),
                    screen_id: None,
                    window_id: None,
                    camera_id: None,
                    test_pattern: false,
                },
            );
            coord.enable_microphone();
            let mut request = request;
            request.expected_source_revision =
                coord.snapshot("test-session").unwrap().source_revision;
            coord.admit(&request).unwrap();
            let cancelled_now = coord.cancellation(&request).unwrap();
            drop(cancelled);
            drop(coord);
            (request, coordinator, cancelled_now)
        };
        let handle = bus.session.switch_handle();
        let open_count = count.clone();
        let task = tokio::spawn(async move {
            handle
                .replace_with(request, coordinator, cancelled, move |id| {
                    open_live_microphone(id, open_count.clone(), 0.3)
                })
                .await
        });
        wait_until(
            || bus.session.status().generation > 0,
            "the exclusive release",
        )
        .await;
        mic_release.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("the retry never waits on the closing system capture")
            .unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            system.owned_producer_count(),
            1,
            "the system capture was still closing throughout"
        );
        system_release.send(()).unwrap();
        wait_until(
            || system.owned_producer_count() == 0,
            "system capture close",
        )
        .await;
        let _ = bus.finish();
    }

    // ---- Pure mixer pieces ---------------------------------------------------

    fn stereo(left: f32, right: f32, frames: usize) -> Vec<f32> {
        (0..frames).flat_map(|_| [left, right]).collect()
    }

    #[test]
    fn the_mic_is_folded_and_gained_while_system_keeps_its_stereo_and_own_gain() {
        let mixed = mix_chunk(
            &stereo(0.2, 0.1, 480),
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: -6.0,
                muted: false,
            },
            FoldPlan::one_shot(&stereo(0.2, 0.1, 480), 2),
            &stereo(0.3, -0.1, 480),
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 6.0,
                muted: false,
            },
            None,
            PeakLimiter::default(),
        );
        let microphone = (0.15 * crate::audio::db_to_gain(-6.0)).clamp(-1.0, 1.0);
        let system = crate::audio::db_to_gain(6.0);
        assert_eq!(
            mixed.microphone,
            crate::audio::process_interleaved_f32(
                &stereo(0.2, 0.1, 480),
                2,
                AudioProcessingSettings {
                    noise_suppression: Default::default(),
                    gain_db: -6.0,
                    muted: false
                }
            ),
            "the microphone keeps exactly today's processing"
        );
        assert_eq!(mixed.microphone[..2], [microphone, microphone]);
        assert_eq!(mixed.system[..2], [0.3 * system, -0.1 * system]);
        assert_eq!(
            mixed.output[..2],
            [microphone + 0.3 * system, microphone - 0.1 * system]
        );
        assert!(mixed.limiter.idle());
        assert!(mixed.clipped.iter().all(|clipped| !clipped));
    }

    #[test]
    fn mic_mute_never_mutes_system_audio_and_system_silence_never_mutes_the_mic() {
        let muted_mic = mix_chunk(
            &stereo(0.4, 0.4, 480),
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 0.0,
                muted: true,
            },
            FoldPlan::one_shot(&stereo(0.4, 0.4, 480), 2),
            &stereo(0.3, 0.2, 480),
            AudioProcessingSettings::default(),
            None,
            PeakLimiter::default(),
        );
        assert!(muted_mic.microphone.iter().all(|sample| *sample == 0.0));
        assert_eq!(muted_mic.output[..2], [0.3, 0.2]);
        let silent_system = mix_chunk(
            &stereo(0.4, 0.4, 480),
            AudioProcessingSettings::default(),
            FoldPlan::one_shot(&stereo(0.4, 0.4, 480), 2),
            &stereo(0.3, 0.2, 480),
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 0.0,
                muted: true,
            },
            None,
            PeakLimiter::default(),
        );
        assert_eq!(silent_system.output[..2], [0.4, 0.4]);
    }

    #[test]
    fn limiter_holds_the_ceiling_counts_clipping_and_releases_to_exact_unity() {
        let mut limiter = PeakLimiter::default();
        let mut loud = stereo(1.4, -0.7, 480);
        let mut clipped = vec![false; loud.len()];
        limiter.process(&mut loud, &mut clipped);
        assert!(
            loud.iter()
                .all(|sample| sample.abs() <= LIMITER_CEILING + 1.0e-6)
        );
        assert!((loud[0] - LIMITER_CEILING).abs() < 1.0e-6);
        assert!((loud[1] / loud[0] + 0.5).abs() < 1.0e-6, "linked stereo");
        assert_eq!(clipped.iter().filter(|clipped| **clipped).count(), 480);
        // Release: about 50 ms to recover 63%, then exact unity again.
        let mut quiet = stereo(0.25, 0.25, 2_400);
        let mut clipped = vec![false; quiet.len()];
        limiter.process(&mut quiet, &mut clipped);
        let recovered = quiet[quiet.len() - 2] / 0.25;
        let expected = 1.0 - (1.0 - LIMITER_CEILING / 1.4) * (-1.0_f32).exp();
        assert!(
            (recovered - expected).abs() < 0.01,
            "{recovered} vs {expected}"
        );
        for _ in 0..100 {
            let mut chunk = stereo(0.25, 0.25, 480);
            limiter.process(&mut chunk, &mut vec![false; 960]);
        }
        assert!(limiter.idle());
        let mut unity = stereo(0.25, -0.5, 480);
        limiter.process(&mut unity, &mut vec![false; 960]);
        assert_eq!(unity, stereo(0.25, -0.5, 480), "an idle limiter is a no-op");
    }

    // ---- Plan 200 A2: the microphone-only path is limited too -----------------

    /// Writes `raw` chunk by chunk through the microphone-only path with one
    /// fold and one limiter across the stream, as the bus does.
    fn write_mic_only(
        raw: &[f32],
        settings: AudioProcessingSettings,
    ) -> (Vec<u8>, u64, PeakLimiter) {
        let settings = AudioProcessingSettingsHandle::new(settings);
        let mut fold = VoiceFold::default();
        let mut limiter = PeakLimiter::default();
        let mut bytes = Vec::new();
        let mut clipped = 0;
        let now = Instant::now();
        for chunk in raw.chunks(CHUNK_FRAMES * 2) {
            let write = write_chunk_with_clock(
                &mut bytes,
                chunk,
                &settings,
                fold.plan(chunk, 2),
                limiter,
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                || now,
                || {},
            )
            .unwrap();
            assert_eq!(write.written.stale_from, None);
            limiter = write.limiter;
            clipped += write.clipped_samples;
        }
        (bytes, clipped, limiter)
    }

    /// A 440 Hz tone at `amplitude` on both channels, `frames` long.
    fn mic_tone(frames: usize, amplitude: f32) -> Vec<f32> {
        (0..frames)
            .flat_map(|position| {
                let sample =
                    amplitude * (std::f32::consts::TAU * 440.0 * position as f32 / 48_000.0).sin();
                [sample, sample]
            })
            .collect()
    }

    #[test]
    fn a_mic_under_the_ceiling_writes_exactly_the_unlimited_bytes() {
        // +3 dB on a 0.6 tone peaks at 0.85, under the 0.891 ceiling.
        let settings = AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 3.0,
            muted: false,
        };
        let raw = mic_tone(48_000, 0.6);
        let (bytes, clipped, limiter) = write_mic_only(&raw, settings);
        let mut fold = VoiceFold::default();
        let unlimited = raw
            .chunks(CHUNK_FRAMES * 2)
            .flat_map(|chunk| {
                crate::audio::fold_interleaved_f32(chunk, 2, settings, fold.plan(chunk, 2), true)
            })
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(bytes, unlimited, "unity gain is exact");
        assert_eq!(clipped, 0);
        assert!(limiter.idle());
        // A muted microphone keeps its signed zeros too.
        let (muted, _, _) = write_mic_only(
            &raw,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 3.0,
                muted: true,
            },
        );
        let mut fold = VoiceFold::default();
        let unlimited_muted = raw
            .chunks(CHUNK_FRAMES * 2)
            .flat_map(|chunk| {
                crate::audio::fold_interleaved_f32(
                    chunk,
                    2,
                    AudioProcessingSettings {
                        noise_suppression: Default::default(),
                        gain_db: 3.0,
                        muted: true,
                    },
                    fold.plan(chunk, 2),
                    true,
                )
            })
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(muted, unlimited_muted);
    }

    #[test]
    fn a_hot_mic_is_limited_under_the_ceiling_and_counted_not_clamped() {
        // +12 dB on a 0.5 tone peaks near 2.0: the old path clamped it at
        // full scale, flat-topping every peak.
        let settings = AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 12.0,
            muted: false,
        };
        let raw = mic_tone(48_000, 0.5);
        let (bytes, clipped, _) = write_mic_only(&raw, settings);
        let samples = bytes
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert!(
            samples
                .iter()
                .all(|sample| sample.abs() <= LIMITER_CEILING + 1.0e-6),
            "the limiter holds the -1 dBFS ceiling"
        );
        assert!(samples.iter().any(|sample| sample.abs() > 0.85));
        assert!(clipped > 0, "the clipped counter rises");
    }

    #[test]
    fn the_mic_only_ingredient_matches_the_mixed_paths() {
        // Plan 157 / plan 200 A2: the Microphone file and meter get the same
        // signal whether or not anything is mixed: the clamped ingredient,
        // not the limited output.
        let settings = AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 12.0,
            muted: false,
        };
        let raw = mic_tone(CHUNK_FRAMES, 0.5);
        let handle = AudioProcessingSettingsHandle::new(settings);
        let now = Instant::now();
        let write = write_chunk_with_clock(
            &mut Vec::new(),
            &raw,
            &handle,
            FoldPlan::one_shot(&raw, 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            || now,
            || {},
        )
        .unwrap();
        let mixed = mix_chunk(
            &raw,
            settings,
            FoldPlan::one_shot(&raw, 2),
            &vec![0.0; raw.len()],
            AudioProcessingSettings::default(),
            None,
            PeakLimiter::default(),
        );
        assert_eq!(write.microphone, mixed.microphone);
        assert!(write.microphone.contains(&1.0));
        assert!(
            write
                .written
                .samples
                .iter()
                .all(|sample| sample.abs() <= LIMITER_CEILING + 1.0e-6)
        );
    }

    #[test]
    fn enable_ramp_joins_at_the_first_captured_frame_and_closes_within_5ms() {
        let mut ramp = EnableRamp::default();
        let mut samples = stereo(0.8, 0.8, 480);
        let mut captured = vec![false; 480];
        captured[100..].fill(true);
        ramp.apply(&mut samples, &captured);
        assert!(samples[..200].iter().all(|sample| *sample == 0.0));
        assert_eq!(samples[(100 + 120) * 2], 0.8 * 0.5);
        assert!(
            samples[(100 + 240) * 2..]
                .iter()
                .all(|sample| *sample == 0.8)
        );
        ramp.closing = true;
        let mut samples = stereo(0.8, 0.8, 480);
        ramp.apply(&mut samples, &[true; 480]);
        assert_eq!(samples[0], 0.8 * 239.0 / 240.0);
        assert!(samples[239 * 2..].iter().all(|sample| *sample == 0.0));
        assert!(ramp.closed());
        let steps = [0.8_f32]
            .iter()
            .chain(samples.iter().step_by(2))
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .fold(0.0_f32, f32::max);
        assert!(steps <= 0.8 / 240.0 + 1.0e-6);
    }

    pub(super) fn test_slot(
        delay_frames: u64,
    ) -> (SourceSlot, mpsc::Sender<AudioFrame>, ProducerFailure) {
        let (sender, receiver) = mpsc::channel();
        let (completion_guard, completion) = completion_channel();
        drop(completion_guard);
        let failure = quiet_failure();
        let producer = SystemAudioProducer {
            producer: ManagedProducer {
                device_id: "system-audio:default".into(),
                device_name: "System audio".into(),
                receiver: Some(receiver),
                stats: Arc::new(AudioCaptureStats::default()),
                stop: None,
                completion: Some(completion),
                stop_cause: None,
                #[cfg(debug_assertions)]
                caption_injector: None,
            },
            failure: Some(failure.clone()),
        };
        (
            SourceSlot::new(
                SourceRole::System,
                producer,
                0,
                delay_frames,
                SYSTEM_AUDIO_PLAYOUT_DELAY,
            ),
            sender,
            failure,
        )
    }

    #[test]
    fn ten_seconds_without_a_single_system_buffer_is_not_loss_but_a_failure_is() {
        let epoch = Instant::now();
        let (mut slot, sender, failure) = test_slot(0);
        for _ in 0..1_000 {
            assert_eq!(slot.ingest(epoch), None);
            assert!(slot.render().samples.iter().all(|sample| *sample == 0.0));
        }
        assert_eq!(slot.timeline.cursor(), 480_000, "10 s of bus time");
        assert!(slot.exit.is_none());
        *failure.lock().unwrap() = Some("didStopWithError".into());
        assert_eq!(slot.ingest(epoch).as_deref(), Some("didStopWithError"));
        *failure.lock().unwrap() = None;
        drop(sender);
        assert_eq!(
            slot.ingest(epoch).as_deref(),
            Some("System audio stopped delivering audio.")
        );
    }

    #[test]
    fn system_frames_before_the_video_epoch_are_trimmed_per_source() {
        let epoch = Instant::now() - Duration::from_secs(1);
        let (mut slot, sender, _failure) = test_slot(0);
        // 960 frames ending 10 ms after the epoch: the first 480 predate it.
        let packets = signal_packets(
            epoch - Duration::from_millis(10),
            0,
            960,
            960,
            system_signal,
        );
        sender.send(packets[0].clone()).unwrap();
        assert_eq!(slot.ingest(epoch), None);
        assert_eq!(slot.timeline.losses().discarded_before_epoch, 480);
        slot.ramp.joined = true;
        slot.ramp.level = RAMP_FRAMES;
        let chunk = slot.render();
        assert!(chunk.captured.iter().all(|captured| *captured));
        assert_eq!(&chunk.samples[..], &packets[0].samples[960..]);
    }

    #[test]
    fn system_sound_too_old_to_place_counts_as_lost() {
        let now = Instant::now();
        let epoch = now - Duration::from_secs(5);
        let (mut slot, _sender, _failure) = test_slot(0);
        let packets = signal_packets(now - MAX_FRAME_AGE * 2, 0, 960, 960, system_signal);
        assert!(matches!(
            slot.place(packets[0].clone(), epoch, now),
            PlaceOutcome::Refused
        ));
        assert_eq!(slot.timeline.losses().discarded_stale, 960);
        assert_eq!(slot.timeline.lost_ahead.frames(), 960);
    }

    /// #3632: after a sleep the capture thread hands over what it slept
    /// through at once, and its queue drops parts of that and of what follows.
    #[test]
    fn sound_after_a_cut_sleep_stays_at_its_time_whatever_the_burst_lost() {
        let now = Instant::now();
        let epoch = now - Duration::from_secs(1);
        let (mut slot, _sender, _failure) = test_slot(0);
        slot.timeline.cursor = 38_400;
        slot.restart_after_sleep();
        for packet in signal_packets(epoch, 19_200, 24_000, 480, system_signal)
            .into_iter()
            .step_by(2)
        {
            slot.place(packet, epoch, now);
        }
        slot.ramp.joined = true;
        slot.ramp.level = RAMP_FRAMES;
        for packet in 80..90 {
            let chunk = slot.render();
            if packet % 2 == 0 {
                let (left, right) = system_signal(packet * 480);
                assert_eq!(chunk.samples[..2], [left, right], "packet {packet}");
            } else {
                assert!(chunk.captured.iter().all(|captured| !captured));
            }
        }
    }

    #[test]
    fn a_first_burst_behind_the_cursor_is_trimmed_not_queued() {
        let epoch = Instant::now() - Duration::from_secs(1);
        let (mut slot, sender, _failure) = test_slot(0);
        slot.timeline.cursor = 9_600; // The slot joined 200 ms in.
        for packet in signal_packets(epoch, 0, 14_400, 960, system_signal) {
            sender.send(packet).unwrap();
        }
        assert_eq!(slot.ingest(epoch), None);
        assert_eq!(slot.timeline.losses().discarded_overlap, 9_600);
        slot.ramp.joined = true;
        slot.ramp.level = RAMP_FRAMES;
        let chunk = slot.render();
        let (left, right) = system_signal(9_600);
        assert_eq!(
            chunk.samples[..2],
            [left, right],
            "no late replay of the backlog"
        );
    }

    #[test]
    fn per_source_bus_delay_shifts_the_slot_by_exactly_n_frames() {
        const DELAY: usize = 1_234;
        let epoch = Instant::now() - Duration::from_secs(1);
        let (mut direct, direct_sender, _a) = test_slot(0);
        let (mut delayed, delayed_sender, _b) = test_slot(DELAY as u64);
        for packet in signal_packets(epoch, 0, 9_600, 960, system_signal) {
            direct_sender.send(packet.clone()).unwrap();
            delayed_sender.send(packet).unwrap();
        }
        for slot in [&mut direct, &mut delayed] {
            assert_eq!(slot.ingest(epoch), None);
            slot.ramp.joined = true;
            slot.ramp.level = RAMP_FRAMES;
        }
        let mut direct_out = Vec::new();
        let mut delayed_out = Vec::new();
        for _ in 0..24 {
            direct_out.extend(direct.render().samples);
            delayed_out.extend(delayed.render().samples);
        }
        assert!(delayed_out[..DELAY * 2].iter().all(|sample| *sample == 0.0));
        assert_eq!(
            &delayed_out[DELAY * 2..],
            &direct_out[..direct_out.len() - DELAY * 2]
        );
    }

    #[test]
    fn sync_offsets_split_into_a_track_shift_and_non_negative_bus_delays() {
        assert_eq!(
            split_sync_offsets(0, 0),
            SyncOffsetSplit {
                track_shift_ms: 0,
                microphone_delay_frames: 0,
                system_delay_frames: 0,
            },
            "the default mic path is unchanged"
        );
        assert_eq!(
            split_sync_offsets(-40, 0),
            SyncOffsetSplit {
                track_shift_ms: -40,
                microphone_delay_frames: 0,
                system_delay_frames: 1_920,
            }
        );
        assert_eq!(
            split_sync_offsets(25, 0),
            SyncOffsetSplit {
                track_shift_ms: 0,
                microphone_delay_frames: 1_200,
                system_delay_frames: 0,
            }
        );
    }

    #[test]
    fn system_producers_have_their_own_pool_and_owned_counter() {
        assert!(!std::ptr::eq(
            SourceRole::System.owned(),
            SourceRole::Microphone.owned()
        ));
        assert!(std::ptr::eq(
            SourceRole::Microphone.owned(),
            &OWNED_PRODUCERS
        ));
        let microphone = Arc::new(AtomicU64::new(0));
        let system = Arc::new(AtomicU64::new(0));
        let _a = ProducerPermit::acquire_in_role(
            SourceRole::Microphone,
            microphone.clone(),
            microphone.clone(),
        )
        .unwrap();
        let _b = ProducerPermit::acquire_in_role(
            SourceRole::Microphone,
            microphone.clone(),
            microphone.clone(),
        )
        .unwrap();
        let _system =
            ProducerPermit::acquire_in_role(SourceRole::System, system.clone(), system.clone())
                .unwrap();
        assert!(
            ProducerPermit::acquire_in_role(SourceRole::System, system.clone(), system.clone())
                .is_err(),
            "one system producer at a time"
        );
        assert_eq!(microphone.load(Ordering::Acquire), 2);
    }
}

#[cfg(test)]
mod rnnoise_bus_tests {
    use super::*;
    use crate::protocol::MicrophoneNoiseSuppression;

    fn timeline(samples: &[f32]) -> AudioTimeline {
        let mut timeline = AudioTimeline::new();
        assert!(timeline.push(0, 0, frame(samples)));
        timeline
    }
    fn frame(samples: &[f32]) -> AudioFrame {
        AudioFrame {
            timestamp_micros: 0,
            captured_within: None,
            captured_at: Instant::now(),
            sample_rate: 48000,
            channels: 2,
            samples: samples.iter().flat_map(|s| [*s, *s]).collect(),
        }
    }
    fn controls(gain_db: f32) -> AudioProcessingSettings {
        AudioProcessingSettings {
            gain_db,
            muted: false,
            noise_suppression: MicrophoneNoiseSuppression::Rnnoise,
        }
    }
    fn signal(length: usize) -> Vec<f32> {
        (0..length)
            .map(|i| (i as f32 * 0.071).sin() * 0.12)
            .collect()
    }

    /// Queues `input` as the next source hop (two hops ahead of the cursor,
    /// as the bus's playout headroom keeps it), prepares the chunk at the
    /// cursor and renders it. The prepare consumes the hop just queued.
    fn hop(
        timeline: &mut AudioTimeline,
        stage: &mut MicrophoneDenoiseTimeline,
        next: &mut u64,
        input: &[f32],
        settings: AudioProcessingSettings,
    ) -> PreparedDenoise {
        assert!(timeline.push(0, *next, frame(input)));
        *next += input.len() as u64;
        let prepared = stage.prepare_or_silence(timeline, settings, None, true);
        timeline.render_with_provenance();
        prepared
    }

    /// A frame the processor refuses (NaN here, a frame past the headroom
    /// below) silences that chunk with exact zeros and no captured
    /// provenance, the stage re-syncs as after a discard, the model recovers
    /// on clean input, and the episode is reported once until a second of
    /// clean processing has passed.
    #[test]
    fn rnnoise_invalid_input_silences_the_chunk_and_reports_once_per_episode() {
        let mut timeline = AudioTimeline::new();
        let mut stage = MicrophoneDenoiseTimeline::new();
        stage.wet_mix = 1.0;
        let on = controls(0.0);
        assert!(timeline.push(0, 0, frame(&signal(960))));
        let mut next = 960;
        let mut peak = 0.0_f32;
        for _ in 0..40 {
            let prepared = hop(&mut timeline, &mut stage, &mut next, &signal(480), on);
            assert!(prepared.report.is_none());
            peak = prepared.wet.iter().fold(peak, |peak, s| peak.max(s.abs()));
        }
        assert!(peak > 0.001, "wet output before the fault: {peak}");

        // `push` refuses a non-finite packet, so the corrupt hop is queued
        // directly; the prepare reads it through the lookahead.
        timeline.packets.push_back(QueuedPcm {
            start: next,
            samples: vec![f32::NAN; 960],
        });
        next += 480;
        let prepared = stage.prepare_or_silence(&timeline, on, None, true);
        timeline.render_with_provenance();
        let reason = prepared.report.expect("the first refusal is reported");
        assert!(reason.contains("non-finite"), "{reason}");
        assert!(prepared.wet.iter().all(|s| *s == 0.0), "exact zeros");
        assert!(
            prepared.captured.iter().all(|c| !c),
            "a silenced chunk is not captured"
        );
        assert!(stage.generation.is_none(), "the stage re-syncs");
        assert!(stage.silenced_episode);

        // The corrupt hop stays in the lookahead for two more chunks: still
        // zeros, still the same episode.
        for _ in 0..2 {
            let prepared = hop(&mut timeline, &mut stage, &mut next, &signal(480), on);
            assert!(prepared.report.is_none(), "one event per episode");
            assert!(prepared.wet.iter().all(|s| *s == 0.0));
            assert!(prepared.captured.iter().all(|c| !c));
        }
        // Clean input: the fresh model produces wet output again.
        let mut peak = 0.0_f32;
        for _ in 0..50 {
            let prepared = hop(&mut timeline, &mut stage, &mut next, &signal(480), on);
            assert!(prepared.report.is_none());
            assert!(prepared.wet.iter().all(|s| s.is_finite()));
            peak = prepared.wet.iter().fold(peak, |peak, s| peak.max(s.abs()));
        }
        assert!(peak > 0.001, "wet output after recovery: {peak}");
        // A frame past the headroom half a second later is the same episode.
        let prepared = hop(&mut timeline, &mut stage, &mut next, &[65.0; 480], on);
        assert!(
            prepared.report.is_none(),
            "same episode: nothing new to say"
        );
        assert!(prepared.wet.iter().all(|s| *s == 0.0));
        assert!(prepared.captured.iter().all(|c| !c));
        for _ in 0..2 {
            let prepared = hop(&mut timeline, &mut stage, &mut next, &signal(480), on);
            assert!(prepared.report.is_none());
            assert!(prepared.wet.iter().all(|s| *s == 0.0));
        }
        // More than a second of clean processing ends the episode.
        for _ in 0..110 {
            assert!(
                hop(&mut timeline, &mut stage, &mut next, &signal(480), on)
                    .report
                    .is_none()
            );
        }
        assert!(!stage.silenced_episode);
        let prepared = hop(&mut timeline, &mut stage, &mut next, &[65.0; 480], on);
        assert!(
            prepared.report.is_some(),
            "a refusal after a second of clean input is a new episode"
        );
        assert!(prepared.wet.iter().all(|s| *s == 0.0));
    }

    /// Off with the model retained: a refused frame only resets the model.
    /// The dry chunk is written unchanged and no episode is reported.
    #[test]
    fn rnnoise_invalid_input_while_off_only_resets_and_keeps_the_dry_chunk() {
        let mut timeline = AudioTimeline::new();
        let mut stage = MicrophoneDenoiseTimeline::new();
        assert!(timeline.push(0, 0, frame(&signal(960))));
        let mut next = 960;
        for _ in 0..5 {
            hop(
                &mut timeline,
                &mut stage,
                &mut next,
                &signal(480),
                controls(0.0),
            );
        }
        assert!(stage.processor.is_some());
        let off = AudioProcessingSettings::default();
        for _ in 0..5 {
            let prepared = hop(&mut timeline, &mut stage, &mut next, &signal(480), off);
            assert!(prepared.report.is_none());
        }
        assert!(timeline.push(0, next, frame(&[65.0; 480])));
        for chunk in 0..3 {
            let prepared = stage.prepare_or_silence(&timeline, off, None, true);
            let raw = timeline.render_with_provenance();
            assert!(prepared.report.is_none(), "Off reports no episode");
            assert!(!stage.silenced_episode);
            assert!(
                stage.generation.is_none(),
                "the model forgets the bad input"
            );
            assert!(
                stage.processor.is_some(),
                "the model stays warm for the next On"
            );
            assert!(prepared.wet.iter().all(|s| *s == 0.0));
            let fold = FoldPlan::one_shot(&raw.samples, 2);
            assert!(
                stage
                    .select(&raw, &prepared.wet, &prepared.captured, off, fold)
                    .is_none(),
                "the dry chunk is written as is"
            );
            assert!(
                raw.captured.iter().all(|c| *c),
                "dry provenance is untouched"
            );
            if chunk == 2 {
                assert_eq!(raw.samples[0], 65.0, "the hot frame itself stays dry");
            }
        }
    }

    /// At full wet the dry term is zero by construction: a non-finite raw
    /// sample never reaches the writer through `NaN * 0`.
    #[test]
    fn rnnoise_full_wet_select_never_multiplies_a_non_finite_dry_sample() {
        let mut stage = MicrophoneDenoiseTimeline::new();
        stage.wet_mix = 1.0;
        let raw = RenderedPcm {
            samples: vec![f32::NAN; 960],
            captured: vec![true; 480],
        };
        let wet = vec![0.0; 960];
        let captured = vec![false; 480];
        let fold = FoldPlan::one_shot(&[0.0; 960], 2);
        let selected = stage
            .select(&raw, &wet, &captured, controls(0.0), fold)
            .unwrap();
        assert!(selected.samples.iter().all(|s| *s == 0.0));
        assert!(selected.captured.iter().all(|c| !c));
    }

    /// Mid-ramp the dry term still counts, but a non-finite dry sample is
    /// silence there too.
    #[test]
    fn rnnoise_ramping_select_treats_a_non_finite_dry_sample_as_silence() {
        let mut stage = MicrophoneDenoiseTimeline::new();
        let mut samples = vec![0.25; 960];
        samples[0] = f32::NAN;
        samples[1] = f32::NAN;
        samples[200] = f32::INFINITY;
        let raw = RenderedPcm {
            samples,
            captured: vec![true; 480],
        };
        let wet = vec![0.0; 960];
        let captured = vec![false; 480];
        let fold = FoldPlan::one_shot(&[0.25; 960], 2);
        let selected = stage
            .select(&raw, &wet, &captured, controls(0.0), fold)
            .unwrap();
        assert!(selected.samples.iter().all(|s| s.is_finite()));
        assert_eq!(selected.samples[0], 0.0, "the NaN frame is silence");
        assert!(
            selected.samples[400] > 0.0,
            "the ramp still carries the clean dry signal"
        );
    }

    #[test]
    fn rnnoise_source_indexed_output_matches_direct_dsp_and_exact_stop_horizon() {
        let samples = signal(4807);
        let mut timeline = timeline(&samples);
        let mut prepared = MicrophoneDenoiseTimeline::new();
        let mut actual = Vec::new();
        let mut direct = crate::microphone_denoise::RnnoiseProcessor::new();
        let mut expected = Vec::new();
        for chunk in samples.chunks(480) {
            let mut input = [0.0; 480];
            for (to, from) in input.iter_mut().zip(chunk) {
                *to = *from * crate::audio::db_to_gain(6.0);
            }
            expected.extend(direct.process_frame(&input).unwrap());
        }
        for _ in 0..2 {
            expected.extend(direct.process_frame(&[0.0; 480]).unwrap());
        }
        while timeline.cursor() < samples.len() as u64 {
            let start = timeline.cursor();
            let (wet, _) = prepared
                .prepare(
                    &timeline,
                    AudioProcessingSettings {
                        muted: true,
                        ..controls(6.0)
                    },
                    Some(samples.len() as u64),
                )
                .unwrap();
            assert_eq!(
                timeline.cursor(),
                start,
                "lookahead must not move output clock"
            );
            assert_eq!(prepared.provenance.len(), 2, "bounded lookahead");
            actual.extend(wet.chunks_exact(2).map(|frame| frame[0]));
            timeline.render_with_provenance();
        }
        assert_eq!(actual, expected[960..960 + actual.len()]);
        assert_eq!(actual.len(), samples.len().div_ceil(480) * 480);
    }

    #[test]
    fn rnnoise_first_activation_is_source_aligned_and_subsequent_bypass_stays_warm() {
        let samples = signal(4800);
        let mut captured = timeline(&samples);
        let mut stage = MicrophoneDenoiseTimeline::new();
        for _ in 0..3 {
            stage.prepare_or_silence(&captured, AudioProcessingSettings::default(), None, true);
            assert!(
                stage.processor.is_none(),
                "default Off must not initialize or run a model"
            );
            captured.render_with_provenance();
        }
        let start = captured.cursor() as usize;
        let actual = stage
            .prepare_or_silence(&captured, controls(0.0), None, true)
            .wet;
        let mut direct = crate::microphone_denoise::RnnoiseProcessor::new();
        let mut expected = [0.0; 480];
        for chunk in samples[start..start + 1440].chunks_exact(480) {
            let input: [f32; 480] = chunk.try_into().unwrap();
            expected = direct.process_frame(&input).unwrap();
        }
        assert_eq!(
            actual
                .chunks_exact(2)
                .map(|frame| frame[0])
                .collect::<Vec<_>>(),
            expected
        );
        captured.render_with_provenance();
        let next = stage.next_input;
        stage.prepare_or_silence(&captured, AudioProcessingSettings::default(), None, true);
        assert_eq!(
            stage.next_input,
            next + 480,
            "bypass after first activation retains history"
        );
    }

    #[test]
    fn rnnoise_no_input_stays_cold_and_retired_source_tail_is_processed() {
        let mut stage = MicrophoneDenoiseTimeline::new();
        let empty = AudioTimeline::new();
        for _ in 0..5 {
            let wet = stage
                .prepare_or_silence(&empty, controls(0.0), None, false)
                .wet;
            assert!(wet.iter().all(|s| *s == 0.0));
        }
        assert!(stage.processor.is_none());
        let mut captured = timeline(&signal(480));
        stage.prepare_or_silence(&captured, controls(0.0), Some(480), false);
        assert!(
            stage.processor.is_some(),
            "captured tail survives producer retirement"
        );
        captured.render_with_provenance();
        let cursor = stage.next_input;
        let wet = stage
            .prepare_or_silence(&captured, controls(0.0), Some(480), false)
            .wet;
        assert_eq!(
            stage.next_input, cursor,
            "empty source does not advance DSP"
        );
        assert!(wet.iter().all(|s| *s == 0.0));
        assert!(stage.generation.is_none());
    }

    #[test]
    fn rnnoise_generation_reset_cannot_emit_old_voice() {
        let mut timeline = timeline(&signal(4800));
        let mut prepared = MicrophoneDenoiseTimeline::new();
        prepared.prepare(&timeline, controls(0.0), None).unwrap();
        timeline.render_with_provenance();
        timeline.select_generation(1);
        let (wet, captured) = prepared.prepare(&timeline, controls(0.0), None).unwrap();
        assert!(wet.iter().all(|s| *s == 0.0));
        assert!(captured.iter().all(|s| !s));
    }

    #[test]
    fn rnnoise_gain_is_consumed_once_and_future_missing_input_is_not_replayed() {
        let mut timeline = timeline(&signal(480));
        let mut prepared = MicrophoneDenoiseTimeline::new();
        prepared.prepare(&timeline, controls(0.0), None).unwrap();
        timeline.render_with_provenance();
        // This capture is on time for output but arrived after the DSP needed
        // that source interval. Its provenance must remain generated silence.
        assert!(timeline.push(0, 480, frame(&signal(1440))));
        let (_, captured) = prepared.prepare(&timeline, controls(12.0), None).unwrap();
        assert!(captured.iter().all(|s| !s));
        assert_eq!(prepared.next_input, 1920);
        assert_eq!(prepared.provenance.len(), 2);
    }

    #[test]
    fn rnnoise_discarded_lookahead_cannot_reappear_and_fresh_capture_recovers() {
        let mut timeline = AudioTimeline::new();
        let mut stage = MicrophoneDenoiseTimeline::new();
        assert!(timeline.push(0, 0, frame(&signal(960))));
        for hop in 0..100 {
            assert!(timeline.push(0, (hop + 2) * 480, frame(&signal(480))));
            stage.prepare(&timeline, controls(0.0), None).unwrap();
            timeline.render_with_provenance();
        }
        // Warm the real model with captured lookahead, then discard it without
        // changing generation or the output cursor, as the stalled bus does.
        let start = timeline.cursor();
        assert!(timeline.push(0, start, frame(&signal(1920))));
        stage.prepare(&timeline, controls(0.0), None).unwrap();
        timeline.render_with_provenance();
        let cursor = timeline.cursor();
        timeline.discard_before(start + 1920);
        assert_eq!(timeline.cursor(), cursor);
        assert_eq!(timeline.losses.discarded_behind_cap, 1440);
        let counters = timeline.counters();
        for _ in 0..3 {
            let (wet, captured) = stage.prepare(&timeline, controls(0.0), None).unwrap();
            assert!(
                wet.iter().all(|sample| *sample == 0.0),
                "no discarded voice or filter tail"
            );
            assert!(captured.iter().all(|captured| !captured));
            timeline.render_with_provenance();
        }
        assert_eq!(
            timeline.counters.generated_frames - counters.generated_frames,
            1440
        );
        assert_eq!(timeline.counters.captured_frames, counters.captured_frames);
        let next = timeline.cursor();
        assert!(timeline.push(0, next, frame(&signal(4800))));
        let mut peak = 0.0_f32;
        for _ in 0..10 {
            let (wet, _) = stage.prepare(&timeline, controls(0.0), None).unwrap();
            peak = wet.iter().fold(peak, |peak, value| peak.max(value.abs()));
            timeline.render_with_provenance();
        }
        assert!(
            peak > 0.001,
            "fresh microphone recovers after discard: {peak}"
        );
    }

    #[test]
    fn rnnoise_bypass_ramp_keeps_late_dry_capture_provenance() {
        let mut timeline = timeline(&signal(480));
        let mut stage = MicrophoneDenoiseTimeline::new();
        stage.wet_mix = 1.0;
        stage.prepare(&timeline, controls(0.0), None).unwrap();
        timeline.render_with_provenance();
        assert!(timeline.push(0, 480, frame(&signal(1440))));
        let (wet, wet_captured) = stage.prepare(&timeline, controls(0.0), None).unwrap();
        assert!(wet_captured.iter().all(|captured| !captured));
        let mut raw = timeline.render_with_provenance();
        let before = timeline.counters();
        let fold = FoldPlan::one_shot(&raw.samples, 2);
        let selected = stage
            .select(
                &raw,
                &wet,
                &wet_captured,
                AudioProcessingSettings::default(),
                fold,
            )
            .unwrap();
        timeline.account_prepared_chunk(&mut raw, &selected.captured);
        assert!(
            raw.captured.iter().all(|captured| *captured),
            "every ramp frame contains captured dry PCM"
        );
        assert_eq!(
            timeline.counters(),
            before,
            "captured dry is never discarded"
        );
        for i in 240..480 {
            let expected = fold.fold(raw.samples[i * 2], raw.samples[i * 2 + 1], i, 480);
            assert_eq!(selected.samples[i * 2], expected);
        }
    }

    #[test]
    fn rnnoise_off_keeps_legacy_pcm_and_toggle_crossfade_is_bounded() {
        let settings = AudioProcessingSettings::default();
        let mut stage = MicrophoneDenoiseTimeline::new();
        assert!(
            stage.processor.is_none(),
            "no model allocation for an idle bus"
        );
        let raw = RenderedPcm {
            samples: vec![0.25; 960],
            captured: vec![true; 480],
        };
        let wet = vec![-0.25; 960];
        let captured = vec![true; 480];
        let fold = FoldPlan::one_shot(&raw.samples, 2);
        assert!(
            stage
                .select(&raw, &wet, &captured, settings, fold)
                .is_none()
        );
        let enabled = stage
            .select(&raw, &wet, &captured, controls(0.0), fold)
            .unwrap();
        assert!(enabled.samples[0] < 0.25 && enabled.samples[0] > 0.24);
        assert_eq!(*enabled.samples.last().unwrap(), -0.25);
        let disabled = stage.select(&raw, &wet, &captured, settings, fold).unwrap();
        assert_eq!(*disabled.samples.last().unwrap(), 0.25);
        assert!(
            stage
                .select(&raw, &wet, &captured, settings, fold)
                .is_none()
        );
    }

    #[test]
    fn rnnoise_prepared_retry_keeps_gain_fixed_but_latest_mute_wins() {
        struct PartialWriter {
            controls: AudioProcessingSettingsHandle,
            bytes: Vec<u8>,
            first: bool,
        }
        impl Write for PartialWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let length = if self.first { 8 } else { bytes.len() };
                self.bytes.extend_from_slice(&bytes[..length]);
                if self.first {
                    self.first = false;
                    self.controls.update(AudioProcessingSettings {
                        muted: true,
                        ..controls(24.0)
                    });
                }
                Ok(length)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let settings = AudioProcessingSettingsHandle::new(controls(12.0));
        let mut writer = PartialWriter {
            controls: settings.clone(),
            bytes: Vec::new(),
            first: true,
        };
        let written = write_prepared_chunk_with_clock(
            &mut writer,
            &[0.2; 960],
            &settings,
            true,
            FoldPlan::one_shot(&[0.2; 960], 2),
            PeakLimiter::default(),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            Instant::now,
            || {},
        )
        .unwrap()
        .written;
        assert_eq!(&written.samples[..2], &[0.2; 2]);
        assert!(written.samples[2..].iter().all(|s| *s == 0.0));
        assert_eq!(writer.bytes.len(), 960 * 4);
    }
}

/// PERF-04: the writer reuses one [`WriterScratch`] for the bus's lifetime.
/// A warmed scratch writes chunks, retries included, without allocating, and
/// a reused scratch writes exactly what a fresh one writes.
#[cfg(test)]
mod writer_scratch_tests {
    use super::*;
    use std::cell::Cell;

    const SAMPLES: usize = CHUNK_FRAMES * 2;

    /// One chunk's write conditions.
    #[derive(Clone, Copy, Debug)]
    struct Scenario {
        mixed: bool,
        sounds: bool,
        prepared: bool,
        samples: usize,
        /// The reader first takes only this many bytes (mid-frame).
        partial: Option<usize>,
        /// Then refuses this many attempts (WouldBlock) before it reads the
        /// rest; each refusal advances the clock 1 ms, so 100 or more go
        /// stale.
        refusals: usize,
        /// The microphone mutes on the first refusal.
        mute_on_refusal: bool,
        /// A drain begins after this many waits.
        drain_after: Option<usize>,
    }

    const BASE: Scenario = Scenario {
        mixed: false,
        sounds: false,
        prepared: false,
        samples: SAMPLES,
        refusals: 0,
        partial: None,
        mute_on_refusal: false,
        drain_after: None,
    };

    /// A FIFO reader under pressure. `bytes` keeps what it read; its capacity
    /// is reserved up front so reading never allocates.
    struct PressuredReader<'a> {
        refusals: usize,
        partial: Option<usize>,
        mute: Option<&'a AudioProcessingSettingsHandle>,
        bytes: Vec<u8>,
    }

    impl Write for PressuredReader<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(partial) = self.partial.take() {
                let length = partial.min(bytes.len());
                self.bytes.extend_from_slice(&bytes[..length]);
                return Ok(length);
            }
            if self.refusals > 0 {
                self.refusals -= 1;
                if let Some(handle) = self.mute.take() {
                    handle.update(AudioProcessingSettings {
                        muted: true,
                        ..handle.load()
                    });
                }
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The raw inputs of chunk `index`: a hot microphone (the limiter
    /// engages), system audio and a sound.
    struct Inputs {
        microphone: Vec<f32>,
        system: Vec<f32>,
        sounds: Vec<f32>,
    }

    fn inputs(index: usize, samples: usize) -> Inputs {
        let wave = |step: f32, amplitude: f32| -> Vec<f32> {
            (0..samples)
                .map(|i| ((i + index * 977) as f32 * step).sin() * amplitude)
                .collect()
        };
        Inputs {
            microphone: wave(0.037, 1.4),
            system: wave(0.011, 0.45),
            sounds: wave(0.053, 0.3),
        }
    }

    /// Everything a chunk write hands downstream, as exact bits.
    #[derive(Debug, PartialEq)]
    struct Snapshot {
        read: Vec<u8>,
        written: Vec<u32>,
        microphone: Vec<u32>,
        system: Option<Vec<u32>>,
        sounds: Option<Vec<u32>>,
        clipped_samples: u64,
        limiter_gain: u32,
        stale_from: Option<usize>,
        silent_from: Option<usize>,
    }

    fn bits(samples: &[f32]) -> Vec<u32> {
        samples.iter().map(|sample| sample.to_bits()).collect()
    }

    /// Writes one chunk through `scratch`, returning what the reader read and
    /// the outcome's scalars. Allocates only through `reader.bytes`' reserve.
    fn write(
        scratch: &mut WriterScratch,
        reader: &mut PressuredReader<'_>,
        scenario: Scenario,
        inputs: &Inputs,
        microphone: &AudioProcessingSettingsHandle,
        system: &AudioProcessingSettingsHandle,
        limiter: PeakLimiter,
    ) -> (WrittenChunk, u64, PeakLimiter, bool) {
        let samples = scenario.samples;
        let raw = &inputs.microphone[..samples];
        let fold = FoldPlan::one_shot(raw, 2);
        let stop = AtomicBool::new(false);
        let draining = AtomicBool::new(false);
        let started = Instant::now();
        let elapsed = Cell::new(0_u64);
        let waits = Cell::new(0_usize);
        let now = || started + Duration::from_millis(elapsed.get());
        let wait = || {
            elapsed.set(elapsed.get() + 1);
            waits.set(waits.get() + 1);
            if scenario.drain_after == Some(waits.get()) {
                draining.store(true, Ordering::Release);
            }
        };
        if scenario.mixed {
            let write = write_prepared_mixed_chunk_into(
                scratch,
                reader,
                raw,
                microphone,
                scenario.prepared,
                fold,
                &inputs.system[..samples],
                system,
                scenario.sounds.then(|| &inputs.sounds[..samples]),
                limiter,
                CHUNK_KEPT_AT_LEAST,
                &stop,
                &draining,
                now,
                wait,
            )
            .unwrap();
            (
                write.written,
                write.clipped_samples,
                write.limiter,
                write.sounds,
            )
        } else {
            let write = write_prepared_chunk_into(
                scratch,
                reader,
                raw,
                microphone,
                scenario.prepared,
                fold,
                limiter,
                CHUNK_KEPT_AT_LEAST,
                &stop,
                &draining,
                now,
                wait,
            )
            .unwrap();
            (write.written, write.clipped_samples, write.limiter, false)
        }
    }

    fn snapshot(
        scratch: &mut WriterScratch,
        scenario: Scenario,
        index: usize,
        limiter: PeakLimiter,
    ) -> Snapshot {
        let inputs = inputs(index, scenario.samples);
        let microphone = AudioProcessingSettingsHandle::new(AudioProcessingSettings {
            gain_db: 3.0,
            ..AudioProcessingSettings::default()
        });
        let system = AudioProcessingSettingsHandle::new(AudioProcessingSettings {
            gain_db: -2.0,
            ..AudioProcessingSettings::default()
        });
        let mut reader = PressuredReader {
            refusals: scenario.refusals,
            partial: scenario.partial,
            mute: scenario.mute_on_refusal.then_some(&microphone),
            bytes: Vec::new(),
        };
        let (written, clipped_samples, limiter, sounds) = write(
            scratch,
            &mut reader,
            scenario,
            &inputs,
            &microphone,
            &system,
            limiter,
        );
        Snapshot {
            read: reader.bytes,
            written: bits(&scratch.written),
            microphone: bits(&scratch.microphone),
            system: scenario.mixed.then(|| bits(&scratch.system)),
            sounds: sounds.then(|| bits(&scratch.sounds)),
            clipped_samples,
            limiter_gain: limiter.gain.to_bits(),
            stale_from: written.stale_from,
            silent_from: written.silent_from,
        }
    }

    #[test]
    fn a_reused_writer_scratch_writes_exactly_what_a_fresh_one_writes() {
        let scenarios = [
            Scenario {
                mixed: true,
                sounds: true,
                partial: Some(13),
                ..BASE
            },
            // After a mixed chunk with sounds: the system and sounds buffers
            // are dirty.
            BASE,
            Scenario {
                mixed: true,
                refusals: 3,
                mute_on_refusal: true,
                ..BASE
            },
            Scenario {
                mixed: true,
                sounds: true,
                refusals: 120,
                partial: Some(1_001),
                ..BASE
            },
            Scenario {
                partial: Some(2_052),
                drain_after: Some(2),
                refusals: 4,
                ..BASE
            },
            Scenario {
                samples: SAMPLES / 2,
                mixed: true,
                ..BASE
            },
            Scenario {
                prepared: true,
                refusals: 2,
                partial: Some(5),
                mute_on_refusal: true,
                ..BASE
            },
            Scenario {
                mixed: true,
                sounds: true,
                prepared: true,
                refusals: 7,
                ..BASE
            },
            BASE,
        ];
        let mut reused = WriterScratch::default();
        let mut reused_limiter = PeakLimiter::default();
        let mut fresh_limiter = PeakLimiter::default();
        let (mut limited, mut stale, mut drained) = (false, false, false);
        for (index, scenario) in scenarios.into_iter().enumerate() {
            let fresh = snapshot(
                &mut WriterScratch::default(),
                scenario,
                index,
                fresh_limiter,
            );
            let again = snapshot(&mut reused, scenario, index, reused_limiter);
            assert_eq!(again, fresh, "chunk {index}: {scenario:?}");
            assert_eq!(fresh.read.len(), scenario.samples * 4);
            limited |= fresh.clipped_samples > 0;
            stale |= fresh.stale_from.is_some_and(|from| from > 0);
            drained |= fresh.silent_from.is_some_and(|from| from > 0);
            fresh_limiter.gain = f32::from_bits(fresh.limiter_gain);
            reused_limiter.gain = f32::from_bits(again.limiter_gain);
        }
        // The fixture exercises the limiter, a stale suffix and a drain that
        // begins mid-chunk.
        assert!(limited && stale && drained);
    }

    #[test]
    fn a_warmed_writer_scratch_writes_chunks_without_allocating() {
        let scenarios = [
            BASE,
            Scenario {
                mixed: true,
                ..BASE
            },
            Scenario {
                mixed: true,
                sounds: true,
                ..BASE
            },
            Scenario {
                refusals: 10,
                partial: Some(13),
                mute_on_refusal: true,
                ..BASE
            },
            Scenario {
                mixed: true,
                sounds: true,
                refusals: 10,
                partial: Some(13),
                mute_on_refusal: true,
                ..BASE
            },
            Scenario {
                mixed: true,
                refusals: 120,
                ..BASE
            },
        ];
        let all = inputs(0, SAMPLES);
        let microphone = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let system = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let mut scratch = WriterScratch::default();
        let mut limiter = PeakLimiter::default();
        let mut reader = PressuredReader {
            refusals: 0,
            partial: None,
            mute: None,
            bytes: Vec::with_capacity(SAMPLES * 4),
        };
        let mut run = |scratch: &mut WriterScratch, limiter: &mut PeakLimiter| {
            for scenario in scenarios {
                microphone.update(AudioProcessingSettings::default());
                reader.refusals = scenario.refusals;
                reader.partial = scenario.partial;
                reader.mute = scenario.mute_on_refusal.then_some(&microphone);
                reader.bytes.clear();
                let (written, _, after, _) = write(
                    scratch,
                    &mut reader,
                    scenario,
                    &all,
                    &microphone,
                    &system,
                    *limiter,
                );
                assert_eq!(reader.bytes.len(), SAMPLES * 4);
                assert_eq!(written.stale_from.is_some(), scenario.refusals >= 100);
                *limiter = after;
            }
        };
        // Warm-up: the first chunks size the buffers.
        run(&mut scratch, &mut limiter);
        let ((), allocations) = crate::test_alloc::count_allocations(|| {
            for _ in 0..20 {
                run(&mut scratch, &mut limiter);
            }
        });
        assert_eq!(allocations, 0, "a warmed writer allocated");
    }
}

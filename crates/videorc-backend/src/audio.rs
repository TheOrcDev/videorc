use std::collections::VecDeque;
#[cfg(all(test, unix))]
use std::fs::File;
use std::path::{Path, PathBuf};
#[cfg(all(test, unix))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
#[cfg(any(test, debug_assertions))]
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::protocol::{AudioMeterResult, AudioMeterStatus, Device, DeviceKind, DeviceStatus};

#[cfg(debug_assertions)]
#[path = "audio_fixture_clock.rs"]
pub(crate) mod fixture_clock;

#[cfg(debug_assertions)]
#[path = "audio_fixture_pcm.rs"]
mod fixture_pcm;

pub const NATIVE_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const NATIVE_AUDIO_CHANNELS: u16 = 2;
const WINDOWS_DSHOW_MICROPHONE_PREFIX: &str = "microphone:windows-dshow:";
/// Minimum elapsed capture time before audio-capture coverage is meaningful — below this
/// the sampled count is too noisy (start-up jitter, FIFO preroll) to judge a gap.
pub const AUDIO_COVERAGE_WARMUP_SECS: f64 = 3.0;
// CoreAudio must never block on the realtime callback. The recording bridge can briefly
// stop reading the audio FIFO while probing/flushing the H.264 video FIFO, so keep a
// bounded multi-second packet cushion instead of dropping valid mic callbacks.
// Only the macOS source, the debug contract source and tests read it.
#[cfg_attr(
    not(any(target_os = "macos", debug_assertions, test)),
    allow(dead_code)
)]
const AUDIO_RING_CAPACITY_PACKETS: usize = 1024;
const METER_SAMPLE_DURATION: Duration = Duration::from_millis(700);
// FFmpeg's demux thread for the session audio FIFO. Gain and mute are applied
// by the bus at write time, so this queue never delays a control change; its
// depth is only headroom for a stalled muxer (mpegts probing at start, a slow
// output). At 4 packets (~85 ms) the demux thread blocked, the 64 KiB Darwin
// pipe filled in 170 ms gulps, and the bus writer spun on WouldBlock while
// 128-frame microphone callbacks piled up and were dropped (plan 056).
pub const NATIVE_AUDIO_FFMPEG_QUEUE_SIZE: u32 = 1024;
/// Once a warmed native microphone stops producing callbacks for this long,
/// retire its producer as a source loss. The session bus keeps its FIFO open
/// with paced silence and can accept an explicitly selected replacement.
pub(crate) const NATIVE_AUDIO_SOURCE_STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// Reserved CoreAudio id used only by the maintained debug caption smoke.
/// A release build does not compile the synthetic source or its RPC handle.
#[cfg(debug_assertions)]
pub const CAPTION_CONTRACT_TEST_DEVICE_ID: u32 = u32::MAX;
#[cfg(debug_assertions)]
const CAPTION_CONTRACT_TEST_PACKET_MS: u64 = 20;

/// Fraction of the expected audio sample-frames that were actually captured over the
/// elapsed window: `captured / (elapsed × sample_rate)`. 1.0 means full real-time
/// coverage; values meaningfully below 1.0 indicate the mic stalled (a capture gap).
/// Returns `None` before [`AUDIO_COVERAGE_WARMUP_SECS`] (too little signal) or when the
/// sample rate is zero. Pure and deterministic, so it is unit-tested directly.
pub fn audio_capture_coverage(
    captured_frames: u64,
    elapsed_secs: f64,
    sample_rate: u32,
) -> Option<f64> {
    if sample_rate == 0 || !elapsed_secs.is_finite() || elapsed_secs < AUDIO_COVERAGE_WARMUP_SECS {
        return None;
    }
    let expected = elapsed_secs * f64::from(sample_rate);
    if expected <= 0.0 {
        return None;
    }
    Some(captured_frames as f64 / expected)
}

#[derive(Debug, Clone)]
pub struct AudioFrame {
    pub timestamp_micros: u64,
    pub captured_at: Instant,
    /// The span in which any of it can have been captured, from a source
    /// without capture times (the backup microphone). `captured_at` is then
    /// only where it goes; a mute goes by the span.
    pub captured_within: Option<(Instant, Instant)>,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

/// Authoritative lifecycle of the native microphone input feeding FFmpeg.
///
/// `SourceLost` means the selected input can no longer supply usable audio.
/// The session bus retains the distinction between producer EOF/callback stall
/// and arriving samples rejected by the timeline in `SourceLossReason`.
/// FIFO write failures are downstream failures, never microphone loss, and a
/// user/application stop remains distinguishable from both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAudioInputState {
    Starting,
    Live,
    SourceLost,
    Silent,
    DownstreamClosed,
    Stopped,
}

impl NativeAudioInputState {
    const fn as_u8(self) -> u8 {
        match self {
            Self::Starting => 0,
            Self::Live => 1,
            Self::SourceLost => 2,
            Self::DownstreamClosed => 3,
            Self::Stopped => 4,
            Self::Silent => 5,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Live,
            2 => Self::SourceLost,
            3 => Self::DownstreamClosed,
            4 => Self::Stopped,
            5 => Self::Silent,
            _ => Self::Starting,
        }
    }
}

impl AudioFrame {
    pub fn frame_count(&self) -> usize {
        if self.channels == 0 {
            return 0;
        }
        self.samples.len() / usize::from(self.channels)
    }

    pub(crate) fn duration(&self) -> Duration {
        if self.sample_rate == 0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(self.frame_count() as f64 / f64::from(self.sample_rate))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AudioProcessingSettings {
    pub noise_suppression: crate::protocol::MicrophoneNoiseSuppression,
    pub gain_db: f32,
    pub muted: bool,
}

impl Default for AudioProcessingSettings {
    fn default() -> Self {
        Self {
            noise_suppression: Default::default(),
            gain_db: 0.0,
            muted: false,
        }
    }
}

/// Lock-free controls read by the session bus at each output boundary.
/// Gain and mute share one atomic word so the bus cannot observe a mixed pair
/// from two renderer updates. Device producers enqueue raw normalized PCM.
///
/// The word says what holds when a chunk is written. A mute also belongs to the
/// time it was on: the bus writes what was captured up to seconds ago, so it
/// silences each buffer by its capture time ([`Self::silence_muted`]).
#[derive(Debug, Clone)]
pub struct AudioProcessingSettingsHandle {
    packed: Arc<AtomicU64>,
    mutes: Arc<Mutex<MuteTimes>>,
}

/// How long a mute goes on after it was switched off. A capture time can be late
/// (Pulse stamps by 20 ms, DirectShow's by 10 ms), and what was captured under
/// the mute must not pass for sound from after it.
const MUTE_RELEASE: Duration = Duration::from_millis(40);
/// How long a past mute is remembered: longer than any buffer waits for the bus
/// or in it.
const MUTE_MEMORY: Duration = Duration::from_secs(60);

/// When the microphone was muted.
#[derive(Debug, Default)]
struct MuteTimes {
    /// Past mutes, oldest first, each with its [`MUTE_RELEASE`].
    past: VecDeque<(Option<Instant>, Instant)>,
    /// The mute that is on, from its start. `Some(None)`: on from the beginning.
    on: Option<Option<Instant>>,
}

impl MuteTimes {
    fn set(&mut self, muted: bool, now: Instant) {
        if muted && self.on.is_none() {
            // Within the last one's release it goes on from there, so that quick
            // mutes in a row stay one.
            let last = self.past.pop_back_if(|(_, to)| *to >= now);
            self.on = Some(last.map_or(Some(now), |(from, _)| from));
        } else if !muted && let Some(from) = self.on.take() {
            self.past.push_back((from, now + MUTE_RELEASE));
        }
        let old = |(_, to): &(_, Instant)| now.saturating_duration_since(*to) > MUTE_MEMORY;
        while self.past.front().is_some_and(old) {
            self.past.pop_front();
        }
    }

    /// The parts of `from..to` that were muted.
    fn within(&self, from: Instant, to: Instant) -> impl Iterator<Item = (Instant, Instant)> {
        let past = self.past.iter().map(|(start, end)| (*start, *end));
        let on = self.on.iter().map(move |start| (*start, to));
        past.chain(on)
            .map(move |(start, end)| (start.map_or(from, |start| start.max(from)), end.min(to)))
            .filter(|(start, end)| start < end)
    }
}

impl AudioProcessingSettingsHandle {
    pub fn new(settings: AudioProcessingSettings) -> Self {
        let on = settings.muted.then_some(None);
        Self {
            packed: Arc::new(AtomicU64::new(pack_audio_processing_settings(settings))),
            mutes: Arc::new(Mutex::new(MuteTimes {
                on,
                ..MuteTimes::default()
            })),
        }
    }

    pub fn update(&self, settings: AudioProcessingSettings) {
        // The times first and both under the lock: whoever reads "not muted"
        // finds the mute that just ended.
        let mut mutes = self.mutes.lock().unwrap_or_else(|p| p.into_inner());
        mutes.set(settings.muted, Instant::now());
        self.packed
            .store(pack_audio_processing_settings(settings), Ordering::Release);
    }

    /// Silences what `frame` captured while the microphone was muted, whatever
    /// holds now. Without capture times that is all of it, if any of it may
    /// have been. Returns whether that was so.
    pub(crate) fn silence_muted(&self, frame: &mut AudioFrame) -> bool {
        if let Some((from, to)) = frame.captured_within {
            let muted = self.muted_within(from, to);
            if muted {
                frame.samples.fill(0.0);
            }
            return muted;
        }
        let end = frame.captured_at;
        let start = end.checked_sub(frame.duration()).unwrap_or(end);
        let frames = frame.frame_count();
        let channels = usize::from(frame.channels);
        let position = |at: Instant| {
            at.saturating_duration_since(start).as_secs_f64() * f64::from(frame.sample_rate)
        };
        let mut muted = false;
        let mutes = self.mutes.lock().unwrap_or_else(|p| p.into_inner());
        for (from, to) in mutes.within(start, end) {
            muted = true;
            // A sample that is partly muted is muted. Nothing of the buffer's end
            // may stay for a rounded duration.
            let first = position(from).floor() as usize;
            let last = if to == end {
                frames
            } else {
                (position(to).ceil() as usize).min(frames)
            };
            if first < last {
                frame.samples[first * channels..last * channels].fill(0.0);
            }
        }
        muted
    }

    /// Whether the microphone was muted at any time in `from..to`.
    pub(crate) fn muted_within(&self, from: Instant, to: Instant) -> bool {
        let mutes = self.mutes.lock().unwrap_or_else(|p| p.into_inner());
        mutes.within(from, to).next().is_some()
    }

    pub(crate) fn load(&self) -> AudioProcessingSettings {
        unpack_audio_processing_settings(self.packed.load(Ordering::Acquire))
    }
}

fn normalized_audio_processing_settings(
    settings: AudioProcessingSettings,
) -> AudioProcessingSettings {
    AudioProcessingSettings {
        gain_db: if settings.gain_db.is_finite() {
            settings.gain_db.clamp(-24.0, 24.0)
        } else {
            0.0
        },
        muted: settings.muted,
        noise_suppression: settings.noise_suppression,
    }
}

fn pack_audio_processing_settings(settings: AudioProcessingSettings) -> u64 {
    let settings = normalized_audio_processing_settings(settings);
    u64::from(settings.gain_db.to_bits())
        | (u64::from(settings.muted) << 32)
        | (u64::from(
            settings.noise_suppression == crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
        ) << 33)
}

fn unpack_audio_processing_settings(packed: u64) -> AudioProcessingSettings {
    AudioProcessingSettings {
        gain_db: f32::from_bits(packed as u32),
        muted: ((packed >> 32) & 1) == 1,
        noise_suppression: if ((packed >> 33) & 1) == 1 {
            crate::protocol::MicrophoneNoiseSuppression::Rnnoise
        } else {
            crate::protocol::MicrophoneNoiseSuppression::Off
        },
    }
}

/// Raw-tone controller for the permissionless maintained caption smoke.
///
/// The producer owns the real source cadence. This handle only selects a
/// bounded number of raw packets to fill with a tone; the producer then runs
/// normalizes them without gain/mute. The session bus applies current controls
/// and fans the emitted PCM out to captions and FFmpeg.
#[cfg(debug_assertions)]
#[derive(Debug, Clone)]
pub struct CaptionContractTestAudioInjector {
    raw_peak_bits: Arc<AtomicU64>,
    fixture_cursor: Arc<AtomicU64>,
    packets_remaining: Arc<AtomicU64>,
    packets_generated: Arc<AtomicU64>,
    injection_active: Arc<AtomicBool>,
    source_disconnect_requested: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy)]
pub struct CaptionContractTestAudioInjection {
    pub packets_generated: u64,
    pub raw_peak: f32,
}

#[cfg(debug_assertions)]
impl CaptionContractTestAudioInjector {
    /// Ends the maintained synthetic producer without stopping the recording.
    /// Dropping its sender makes the FIFO writer observe the same producer EOF
    /// as a real native microphone disconnect. Returns true only for the first
    /// request so debug callers can treat retries as idempotent.
    pub fn disconnect_source(&self) -> bool {
        self.source_disconnect_requested
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub async fn inject(
        &self,
        duration_ms: u64,
        raw_peak: f32,
    ) -> Result<CaptionContractTestAudioInjection> {
        if !caption_contract_test_audio_enabled() {
            bail!("Caption contract test audio is disabled.");
        }
        if !raw_peak.is_finite() || !(0.001..=0.5).contains(&raw_peak) {
            bail!("Caption contract test raw peak must be between 0.001 and 0.5.");
        }
        self.injection_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow::anyhow!("A caption contract PCM injection is already active."))?;

        let duration_ms = duration_ms.clamp(CAPTION_CONTRACT_TEST_PACKET_MS, 5_000);
        let packet_count = duration_ms.div_ceil(CAPTION_CONTRACT_TEST_PACKET_MS);
        let before = self.packets_generated.load(Ordering::Acquire);
        self.raw_peak_bits
            .store(u64::from(raw_peak.to_bits()), Ordering::Release);
        self.fixture_cursor.store(0, Ordering::Release);
        self.packets_remaining
            .store(packet_count, Ordering::Release);

        let deadline = tokio::time::Instant::now()
            + Duration::from_millis(duration_ms)
            + Duration::from_secs(2);
        let outcome = loop {
            let generated = self
                .packets_generated
                .load(Ordering::Acquire)
                .saturating_sub(before);
            if generated >= packet_count {
                break Ok(CaptionContractTestAudioInjection {
                    packets_generated: generated,
                    raw_peak,
                });
            }
            if self.stop.load(Ordering::Acquire) {
                break Err(anyhow::anyhow!(
                    "The active native audio session stopped during PCM injection."
                ));
            }
            if self.source_disconnect_requested.load(Ordering::Acquire) {
                break Err(anyhow::anyhow!(
                    "The synthetic native audio source disconnected during PCM injection."
                ));
            }
            if tokio::time::Instant::now() >= deadline {
                break Err(anyhow::anyhow!(
                    "Timed out waiting for the synthetic native audio source."
                ));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };

        self.packets_remaining.store(0, Ordering::Release);
        self.raw_peak_bits.store(0, Ordering::Release);
        self.injection_active.store(false, Ordering::Release);
        outcome
    }
}

#[cfg(debug_assertions)]
fn caption_contract_test_audio_enabled() -> bool {
    std::env::var("VIDEORC_CAPTION_CONTRACT_TEST").as_deref() == Ok("1")
}

/// Plan 260 L1: the backend-host talk-show smoke's room microphone. With it
/// set (and smoke RPC on), the synthetic microphone
/// (`CAPTION_CONTRACT_TEST_DEVICE_ID`) plays tone bursts at this many Hz
/// between injections: the smoke's own host tone, so the backend's room
/// microphone (bridge, tap, processing, publish) carries a tone the mix gates
/// know. Debug builds only, like the synthetic microphone itself.
#[cfg(debug_assertions)]
pub(crate) const ROOM_MICROPHONE_FIXTURE_HZ_ENV: &str = "VIDEORC_ROOM_MICROPHONE_FIXTURE_HZ";

#[cfg(debug_assertions)]
fn room_microphone_fixture_hz() -> Option<f32> {
    if std::env::var("VIDEORC_ENABLE_SMOKE_RPC").as_deref() != Ok("1") {
        return None;
    }
    parse_room_microphone_fixture_hz(&std::env::var(ROOM_MICROPHONE_FIXTURE_HZ_ENV).ok()?)
}

/// A tone in Hz, audible and under Nyquist at 48 kHz.
#[cfg(debug_assertions)]
fn parse_room_microphone_fixture_hz(value: &str) -> Option<f32> {
    let hz = value.trim().parse::<f32>().ok()?;
    (hz.is_finite() && (20.0..=20_000.0).contains(&hz)).then_some(hz)
}

/// One sample of the smoke's host tone at 48 kHz frame `frame`:
/// `0.5 sin(2 pi f t)` for the first 250 ms of every 500 ms, silent between
/// (`aevalsrc=if(lt(mod(t,0.5),0.25),0.5*sin(2*PI*f*t),0)`, the smoke's wav).
#[cfg(debug_assertions)]
fn room_microphone_fixture_sample(frame: u64, hz: f32) -> f32 {
    let rate = u64::from(NATIVE_AUDIO_SAMPLE_RATE);
    if frame % (rate / 2) >= rate / 4 {
        return 0.0;
    }
    let seconds = frame as f64 / rate as f64;
    (0.5 * (std::f64::consts::TAU * f64::from(hz) * seconds).sin()) as f32
}

#[derive(Debug, Default)]
pub struct AudioCaptureStats {
    captured_frames: AtomicU64,
    dropped_frames: AtomicU64,
    generated_frames: AtomicU64,
    fifo_write_errors: AtomicU64,
    recording_window_finished: AtomicBool,
    input_state: AtomicU8,
    source_loss_after_ms: AtomicU64,
    source_loss_event_claimed: AtomicBool,
    // Peak amplitude of the most recent frame window (milli-units, 0..=1000):
    // the Studio mixer's live meter reads this via the diagnostics sampler —
    // no extra device open (post-0.9.4 fix batch F7).
    live_peak_milli: AtomicU64,
    // Loudest processed output peak over the recording window.
    session_peak_milli: AtomicU64,
    // Raw microphone evidence before gain, denoising, ramps and safety mute.
    // Keep capture health independent of intentional output suppression.
    capture_session_peak_milli: AtomicU64,
    received_capture_frames: AtomicU64,
    // Plan 092: the level window the Studio's microphone meter reads while the
    // warm microphone stands by (no session bus runs then). The loudest sample
    // and the loudest per-callback RMS since the last read, in micro-units so
    // quiet rooms keep their resolution down to -120 dBFS. The callback only
    // raises them (`fetch_max`); the sampler reads and clears them.
    window_peak_micro: AtomicU64,
    window_rms_micro: AtomicU64,
    // Coverage must use the same window as the counters. The FIFO writer resets the
    // counters after discarding audio captured before the first video frame, and stop
    // freezes them before FFmpeg finishes flushing. Tracking that exact window avoids
    // counting either startup or finalization latency as a microphone capture gap.
    recording_window: std::sync::Mutex<AudioCaptureWindow>,
    // Plan 200 A3: the device-side sample rate read when the input opened
    // (f64 bits; 0 = not read). Never reset: it describes the device.
    device_sample_rate_bits: AtomicU64,
    // How old the first sample of a buffer is when the capture hands it over,
    // by its own stamp, in microseconds: the delay the driver reports and the
    // buffer's length. 0 = not known. Never reset: it describes the device.
    hand_over_age_micros: AtomicU64,
    /// The backup capture of a microphone the capture worker could not open.
    backup: AtomicBool,
}

#[derive(Debug, Default)]
struct AudioCaptureWindow {
    started_at: Option<Instant>,
    finished_elapsed: Option<Duration>,
}

impl AudioCaptureStats {
    pub fn captured_frames(&self) -> u64 {
        self.captured_frames.load(Ordering::Relaxed)
    }

    /// Plan 200 A3: the input device's own sample rate, when the open read it.
    pub fn device_sample_rate(&self) -> Option<f64> {
        let rate = f64::from_bits(self.device_sample_rate_bits.load(Ordering::Relaxed));
        (rate.is_finite() && rate > 0.0).then_some(rate)
    }

    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub(crate) fn record_device_sample_rate(&self, rate: f64) {
        self.device_sample_rate_bits
            .store(rate.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn mark_backup(&self) {
        self.backup.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_backup(&self) -> bool {
        self.backup.load(Ordering::Relaxed)
    }

    /// The most a buffer's first sample was old when it was handed over.
    /// Zero where the capture doesn't know it.
    pub(crate) fn hand_over_age(&self) -> Duration {
        Duration::from_micros(self.hand_over_age_micros.load(Ordering::Relaxed))
    }

    /// Lock-free, for the realtime callback. `age` is what the driver reports
    /// plus the buffer, never one late buffer: a busy computer must not count.
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub(crate) fn record_hand_over_age(&self, age: Duration) {
        self.hand_over_age_micros
            .fetch_max(age.as_micros() as u64, Ordering::Relaxed);
    }

    /// The age a Pulse microphone's buffers steadily have, measured. It may go
    /// down again: a busy computer can look like a slow microphone at first.
    pub(crate) fn settle_hand_over_age(&self, age: Duration) {
        self.hand_over_age_micros
            .store(age.as_micros() as u64, Ordering::Relaxed);
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn generated_frames(&self) -> u64 {
        self.generated_frames.load(Ordering::Relaxed)
    }

    pub fn live_peak(&self) -> f32 {
        self.live_peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Records one callback's raw peak and RMS into the standby level window.
    /// Lock-free, so the realtime callback may call it. The CoreAudio callback
    /// and the capture worker (plan 260 S1.3, Linux's idle meter) both fill it.
    pub(crate) fn record_level_window(&self, peak: f32, rms: f32) {
        let micro = |value: f32| (value.clamp(0.0, 4.0) * 1_000_000.0) as u64;
        self.window_peak_micro
            .fetch_max(micro(peak), Ordering::Relaxed);
        self.window_rms_micro
            .fetch_max(micro(rms), Ordering::Relaxed);
    }

    /// The loudest peak and RMS (linear) since the last call, then clears both.
    pub(crate) fn take_level_window(&self) -> (f32, f32) {
        let take = |cell: &AtomicU64| cell.swap(0, Ordering::Relaxed) as f32 / 1_000_000.0;
        (take(&self.window_peak_micro), take(&self.window_rms_micro))
    }

    pub fn session_peak(&self) -> f32 {
        self.session_peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub(crate) fn capture_session_peak(&self) -> f32 {
        self.capture_session_peak_milli.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub(crate) fn received_capture_frames(&self) -> u64 {
        self.received_capture_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn record_capture_evidence(&self, frames: u64, peak: f32) {
        self.received_capture_frames
            .fetch_add(frames, Ordering::Relaxed);
        let clamped = (peak.clamp(0.0, 1.0) * 1000.0) as u64;
        self.capture_session_peak_milli
            .fetch_max(clamped, Ordering::Relaxed);
    }

    pub(crate) fn input_state(&self) -> NativeAudioInputState {
        NativeAudioInputState::from_u8(self.input_state.load(Ordering::Acquire))
    }

    pub(crate) fn source_loss_after_ms(&self) -> Option<u64> {
        (self.input_state() == NativeAudioInputState::SourceLost)
            .then(|| self.source_loss_after_ms.load(Ordering::Acquire))
    }

    pub(crate) fn claim_source_loss_event(&self) -> Option<u64> {
        let source_loss_after_ms = self.source_loss_after_ms()?;
        self.source_loss_event_claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| source_loss_after_ms)
    }

    pub(crate) fn mark_source_lost_at(&self, lost_at: Instant) {
        let loss_after_ms = self
            .recording_window_elapsed_at(lost_at)
            .unwrap_or_default()
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        self.source_loss_after_ms
            .store(loss_after_ms, Ordering::Release);
        for from in [NativeAudioInputState::Starting, NativeAudioInputState::Live] {
            if self
                .input_state
                .compare_exchange(
                    from.as_u8(),
                    NativeAudioInputState::SourceLost.as_u8(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                break;
            }
        }
        // The bus and its accounting window continue through device loss.
    }

    pub(crate) fn mark_silent(&self) {
        self.input_state
            .store(NativeAudioInputState::Silent.as_u8(), Ordering::Release);
    }

    pub(crate) fn record_generated_frames(&self, frames: u64) {
        if !self.recording_window_finished() {
            self.generated_frames.fetch_add(frames, Ordering::Relaxed);
        }
    }

    pub(crate) fn mark_live(&self) {
        let _ = self.input_state.compare_exchange(
            NativeAudioInputState::Starting.as_u8(),
            NativeAudioInputState::Live.as_u8(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Plan 076: a source whose timeline loss ended is live again, and a later
    /// loss is reported anew. A stopped source never comes back this way.
    pub(crate) fn mark_recovered(&self) {
        if self
            .input_state
            .compare_exchange(
                NativeAudioInputState::SourceLost.as_u8(),
                NativeAudioInputState::Live.as_u8(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            self.source_loss_event_claimed
                .store(false, Ordering::Release);
        }
    }

    pub(crate) fn mark_downstream_closed(&self) {
        for from in [
            NativeAudioInputState::Starting,
            NativeAudioInputState::Live,
            NativeAudioInputState::Silent,
            NativeAudioInputState::SourceLost,
        ] {
            if self
                .input_state
                .compare_exchange(
                    from.as_u8(),
                    NativeAudioInputState::DownstreamClosed.as_u8(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                break;
            }
        }
    }

    pub(crate) fn mark_stopped(&self) {
        for from in [
            NativeAudioInputState::Starting,
            NativeAudioInputState::Live,
            NativeAudioInputState::Silent,
        ] {
            if self
                .input_state
                .compare_exchange(
                    from.as_u8(),
                    NativeAudioInputState::Stopped.as_u8(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                break;
            }
        }
    }

    pub(crate) fn record_live_peak(&self, peak: f32) {
        let clamped = (peak.clamp(0.0, 1.0) * 1000.0) as u64;
        self.live_peak_milli.store(clamped, Ordering::Relaxed);
        self.session_peak_milli
            .fetch_max(clamped, Ordering::Relaxed);
    }

    pub(crate) fn reset_recording_window(&self) {
        self.reset_recording_window_at(Instant::now());
    }

    fn reset_recording_window_at(&self, started_at: Instant) {
        let mut window = self
            .recording_window
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Prevent the realtime callback from adding a frame between the counter reset and
        // the new epoch becoming authoritative.
        self.recording_window_finished
            .store(true, Ordering::Relaxed);
        self.captured_frames.store(0, Ordering::Relaxed);
        self.dropped_frames.store(0, Ordering::Relaxed);
        self.fifo_write_errors.store(0, Ordering::Relaxed);
        self.session_peak_milli.store(0, Ordering::Relaxed);
        self.capture_session_peak_milli.store(0, Ordering::Relaxed);
        self.received_capture_frames.store(0, Ordering::Relaxed);
        *window = AudioCaptureWindow {
            started_at: Some(started_at),
            finished_elapsed: None,
        };
        self.recording_window_finished
            .store(false, Ordering::Relaxed);
    }

    pub(crate) fn finish_recording_window(&self) {
        self.finish_recording_window_at(Instant::now());
    }

    fn finish_recording_window_at(&self, finished_at: Instant) {
        let mut window = self
            .recording_window
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if window.finished_elapsed.is_some() {
            return;
        }
        self.recording_window_finished
            .store(true, Ordering::Relaxed);
        window.finished_elapsed = window
            .started_at
            .map(|started_at| finished_at.saturating_duration_since(started_at));
    }

    fn recording_window_finished(&self) -> bool {
        self.recording_window_finished.load(Ordering::Relaxed)
    }

    pub(crate) fn recording_window_elapsed_secs(&self) -> Option<f64> {
        self.recording_window_elapsed_at(Instant::now())
            .map(|elapsed| elapsed.as_secs_f64())
    }

    fn recording_window_elapsed_at(&self, sampled_at: Instant) -> Option<Duration> {
        let window = self
            .recording_window
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let started_at = window.started_at?;
        Some(
            window
                .finished_elapsed
                .unwrap_or_else(|| sampled_at.saturating_duration_since(started_at)),
        )
    }

    pub(crate) fn record_captured_frames(&self, frames: u64) {
        if !self.recording_window_finished() {
            self.captured_frames.fetch_add(frames, Ordering::Relaxed);
        }
    }

    pub(crate) fn record_dropped_frames(&self, frames: u64) {
        if !self.recording_window_finished() {
            self.dropped_frames.fetch_add(frames, Ordering::Relaxed);
        }
    }
}

pub struct NativeAudioSource {
    pub device_id: u32,
    pub device_name: String,
    pub(crate) receiver: Option<mpsc::Receiver<AudioFrame>>,
    stats: Arc<AudioCaptureStats>,
    processing_settings: AudioProcessingSettingsHandle,
    stop: Arc<AtomicBool>,
    stop_on_drop: bool,
    #[cfg(debug_assertions)]
    pub(crate) caption_contract_test_injector: Option<CaptionContractTestAudioInjector>,
    #[cfg(debug_assertions)]
    caption_contract_test_producer: Option<thread::JoinHandle<()>>,
    #[cfg(target_os = "macos")]
    audio_unit: Option<coreaudio::audio_unit::AudioUnit>,
}

impl NativeAudioSource {
    /// A cloneable, `Send` handle to the capture stats — lets callers poll mic warmup
    /// across await points without holding the (`!Send`) source itself. `captured_frames`
    /// stays zero until CoreAudio delivers its first callback (the warmed-up signal).
    pub fn stats_handle(&self) -> Arc<AudioCaptureStats> {
        self.stats.clone()
    }
}

impl std::fmt::Debug for NativeAudioSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeAudioSource")
            .field("device_id", &self.device_id)
            .field("device_name", &self.device_name)
            .field("captured_frames", &self.stats.captured_frames())
            .field("dropped_frames", &self.stats.dropped_frames())
            .finish_non_exhaustive()
    }
}

impl Drop for NativeAudioSource {
    fn drop(&mut self) {
        if !self.stop_on_drop {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(debug_assertions)]
        if let Some(producer) = self.caption_contract_test_producer.take() {
            let _ = producer.join();
        }
        #[cfg(target_os = "macos")]
        if let Some(audio_unit) = self.audio_unit.as_mut() {
            let _ = audio_unit.stop();
        }
    }
}

pub use crate::session_audio::SessionAudio as NativeAudioCaptureSession;

pub fn parse_coreaudio_microphone_id(id: &str) -> Option<u32> {
    id.strip_prefix("microphone:coreaudio:")?.parse().ok()
}

pub fn parse_windows_dshow_microphone_id(id: &str) -> Option<String> {
    let encoded = id.strip_prefix(WINDOWS_DSHOW_MICROPHONE_PREFIX)?;
    let bytes = decode_hex(encoded)?;
    String::from_utf8(bytes).ok()
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn windows_dshow_microphone_device_id(device_name: &str) -> String {
    format!(
        "{WINDOWS_DSHOW_MICROPHONE_PREFIX}{}",
        encode_hex(device_name.as_bytes())
    )
}

pub fn native_audio_fifo_path(session_id: &str) -> PathBuf {
    crate::fifo::transport_path(&format!("videorc-audio-{session_id}.f32le"))
}

pub fn create_native_audio_fifo(path: &Path) -> Result<()> {
    crate::fifo::cleanup(path)
        .with_context(|| format!("Could not remove stale audio FIFO {}", path.display()))?;

    crate::fifo::create_audio(path)
        .with_context(|| format!("Could not create audio FIFO {}", path.display()))
}

pub fn start_native_audio_source(
    device_id: u32,
    settings: AudioProcessingSettings,
) -> Result<NativeAudioSource> {
    #[cfg(debug_assertions)]
    if device_id == CAPTION_CONTRACT_TEST_DEVICE_ID
        || device_id == CAPTION_CONTRACT_TEST_DEVICE_ID - 1
    {
        if !caption_contract_test_audio_enabled() {
            bail!("The synthetic microphone requires VIDEORC_CAPTION_CONTRACT_TEST=1.");
        }
        let switch_fixture = std::env::var("VIDEORC_LIVE_SOURCE_SWITCH_TEST").as_deref() == Ok("1");
        if device_id != CAPTION_CONTRACT_TEST_DEVICE_ID && !switch_fixture {
            bail!("The second synthetic microphone requires VIDEORC_LIVE_SOURCE_SWITCH_TEST=1.");
        }
        return start_contract_test_audio_source(settings, device_id, switch_fixture);
    }
    start_platform_audio_source(device_id, settings)
}

pub(crate) struct TrimmedAudioFrame {
    pub(crate) discarded_frames: u64,
    pub(crate) frame: Option<AudioFrame>,
}

pub(crate) fn trim_audio_frame_before_epoch(
    mut frame: AudioFrame,
    epoch: Instant,
) -> TrimmedAudioFrame {
    let frame_count = if frame.channels == 0 {
        0
    } else {
        frame.frame_count()
    };
    if frame_count == 0 || frame.sample_rate == 0 || frame.channels == 0 {
        return TrimmedAudioFrame {
            discarded_frames: frame_count as u64,
            frame: None,
        };
    }

    let frame_end = frame.captured_at;
    let frame_start = frame_end.checked_sub(frame.duration()).unwrap_or(frame_end);
    if frame_end <= epoch {
        return TrimmedAudioFrame {
            discarded_frames: frame_count as u64,
            frame: None,
        };
    }
    if frame_start >= epoch {
        return TrimmedAudioFrame {
            discarded_frames: 0,
            frame: Some(frame),
        };
    }

    let trim_duration = epoch.duration_since(frame_start);
    let frames_to_trim = ((trim_duration.as_secs_f64() * f64::from(frame.sample_rate)).round()
        as usize)
        .min(frame_count);
    if frames_to_trim == 0 {
        return TrimmedAudioFrame {
            discarded_frames: 0,
            frame: Some(frame),
        };
    }
    if frames_to_trim >= frame_count {
        return TrimmedAudioFrame {
            discarded_frames: frame_count as u64,
            frame: None,
        };
    }

    let sample_offset = frames_to_trim * usize::from(frame.channels);
    frame.samples = frame.samples[sample_offset..].to_vec();
    frame.timestamp_micros = frame.timestamp_micros.saturating_add(
        (frames_to_trim as u64).saturating_mul(1_000_000) / u64::from(frame.sample_rate),
    );
    TrimmedAudioFrame {
        discarded_frames: frames_to_trim as u64,
        frame: Some(frame),
    }
}

#[cfg(all(test, unix))]
fn attach_fifo_writer_with_stall_timeout(
    source: NativeAudioSource,
    fifo_path: PathBuf,
    video_epoch: Option<Arc<crate::session_epoch::SessionEpoch>>,
    source_stall_timeout: Duration,
) -> NativeAudioCaptureSession {
    let settings = source.processing_settings.load();
    crate::session_audio::attach(
        Some(source),
        fifo_path,
        video_epoch,
        settings,
        source_stall_timeout,
    )
}

#[cfg(test)]
fn discard_preroll_audio_frames(receiver: &mpsc::Receiver<AudioFrame>) -> u64 {
    let mut discarded = 0_u64;
    while let Ok(frame) = receiver.try_recv() {
        discarded = discarded.saturating_add(frame.frame_count() as u64);
    }
    discarded
}

pub fn sample_native_audio_meter(
    device_id: u32,
    settings: AudioProcessingSettings,
) -> AudioMeterResult {
    match start_native_audio_source(device_id, settings) {
        Ok(source) => sample_meter_from_source(source, METER_SAMPLE_DURATION),
        Err(error) => AudioMeterResult {
            status: permission_or_unavailable(&error.to_string()),
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some(error.to_string()),
        },
    }
}

pub fn list_native_microphones() -> Vec<Device> {
    match list_platform_microphones() {
        Ok(devices) => devices,
        Err(error) => vec![platform_unavailable_microphone(&error.to_string())],
    }
}

fn sample_meter_from_source(mut source: NativeAudioSource, duration: Duration) -> AudioMeterResult {
    let receiver = source
        .receiver
        .take()
        .expect("native audio source receiver is available before sampling meter");
    let started = Instant::now();
    let mut peak = 0.0_f32;
    let mut sum_squares = 0.0_f64;
    let mut samples = 0_u64;

    while started.elapsed() < duration {
        match receiver.recv_timeout(Duration::from_millis(80)) {
            Ok(frame) => {
                for sample in process_interleaved_f32(
                    &frame.samples,
                    usize::from(frame.channels),
                    source.processing_settings.load(),
                ) {
                    let value = sample.abs();
                    peak = peak.max(value);
                    sum_squares += f64::from(value * value);
                    samples += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if samples == 0 {
        return AudioMeterResult {
            status: AudioMeterStatus::NoFrames,
            level: None,
            peak_db: None,
            mean_db: None,
            message: Some(
                "This microphone opened but did not send audio frames. Try a fallback input or another mic."
                    .to_string(),
            ),
        };
    }

    let peak_db = amplitude_to_db(peak);
    let rms = (sum_squares / samples as f64).sqrt() as f32;
    let mean_db = amplitude_to_db(rms);
    let level = db_to_level(peak_db);
    let silent = peak_db <= -55.0;

    AudioMeterResult {
        status: if silent {
            AudioMeterStatus::Silent
        } else {
            AudioMeterStatus::Ready
        },
        level: Some(level),
        peak_db: Some(f64::from(peak_db)),
        mean_db: Some(f64::from(mean_db)),
        message: Some(if silent {
            "Native microphone signal is very low.".to_string()
        } else {
            "Native microphone signal detected.".to_string()
        }),
    }
}

/// Folds a block of interleaved microphone PCM to centered stereo (the voice
/// in both channels), then applies gain and mute and clamps to full scale.
///
/// This is a one-shot fold: the block alone decides how the first two
/// channels combine ([`VoiceFold`]). Live microphone streams keep a
/// [`VoiceFold`] across blocks instead (plan 200 A1); this entry point is for
/// callers without stream state, such as the standby meter, whose input is
/// already folded.
pub fn process_interleaved_f32(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
) -> Vec<f32> {
    let plan = VoiceFold::default().plan(input, source_channels);
    fold_interleaved_f32(input, source_channels, settings, plan, true)
}

/// Applies one block's [`FoldPlan`] plus gain and mute. `clamp` limits the
/// result to full scale; the session bus passes `false` so its peak limiter
/// (not a hard clamp) keeps a hot microphone under the ceiling.
pub(crate) fn fold_interleaved_f32(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
    plan: FoldPlan,
    clamp: bool,
) -> Vec<f32> {
    fold_interleaved_f32_reusing(input, source_channels, settings, plan, clamp, Vec::new())
}

/// [`fold_interleaved_f32`] into a caller-owned buffer, replacing its
/// contents. The session bus reuses one buffer across chunks and write
/// attempts (PERF-04), so a warmed buffer folds without allocating.
pub(crate) fn fold_interleaved_f32_into(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
    plan: FoldPlan,
    clamp: bool,
    output: &mut Vec<f32>,
) {
    // The fold pushes into an owned local (the buffer moved out with its
    // capacity), which keeps the loop as fast as a fresh vector's.
    *output = fold_interleaved_f32_reusing(
        input,
        source_channels,
        settings,
        plan,
        clamp,
        std::mem::take(output),
    );
}

fn fold_interleaved_f32_reusing(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
    plan: FoldPlan,
    clamp: bool,
    mut output: Vec<f32>,
) -> Vec<f32> {
    output.clear();
    if input.is_empty() || source_channels == 0 {
        return output;
    }

    let gain = if settings.muted {
        0.0
    } else {
        db_to_gain(settings.gain_db)
    };
    let frame_count = input.len() / source_channels;
    output.reserve(frame_count * usize::from(NATIVE_AUDIO_CHANNELS));

    for frame_index in 0..frame_count {
        let base = frame_index * source_channels;
        let mono = if source_channels > 1 {
            plan.fold(
                input[base],
                input.get(base + 1).copied().unwrap_or(input[base]),
                frame_index,
                frame_count,
            )
        } else {
            input[base]
        };
        let sample = mono * gain;
        let sample = if clamp {
            sample.clamp(-1.0, 1.0)
        } else {
            sample
        };
        output.push(sample);
        output.push(sample);
    }

    output
}

/// Smoothing time constant of the fold's per-channel level detector.
const VOICE_FOLD_SMOOTHING_SECONDS: f64 = 0.150;
/// A channel this far below the other is noise (the unused input of a
/// two-input interface): the fold uses the louder channel alone.
const VOICE_FOLD_SINGLE_GAP_DB: f64 = 20.0;
/// A single-channel fold returns to averaging once the gap closes under this
/// (hysteresis against the 20 dB entry gap).
const VOICE_FOLD_AVERAGE_GAP_DB: f64 = 12.0;
/// Both channels under this level are averaged: exact zeros stay zero and
/// the fold never gates.
const VOICE_FOLD_SILENCE_DB: f64 = -110.0;

/// How a block weights the first two channels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum FoldMode {
    #[default]
    Average,
    Left,
    Right,
}

impl FoldMode {
    const fn weights(self) -> (f32, f32) {
        match self {
            Self::Average => (0.5, 0.5),
            Self::Left => (1.0, 0.0),
            Self::Right => (0.0, 1.0),
        }
    }

    /// The next mode from the smoothed channel energies (mean squares).
    fn next(self, energy: [f64; 2]) -> Self {
        let db = energy.map(|energy| 10.0 * energy.max(1.0e-30).log10());
        if db[0] < VOICE_FOLD_SILENCE_DB && db[1] < VOICE_FOLD_SILENCE_DB {
            return Self::Average;
        }
        let gap = db[0] - db[1];
        let single = if gap > VOICE_FOLD_SINGLE_GAP_DB {
            Some(Self::Left)
        } else if gap < -VOICE_FOLD_SINGLE_GAP_DB {
            Some(Self::Right)
        } else {
            None
        };
        match (self, single) {
            (_, Some(single)) => single,
            (Self::Left, None) if gap >= VOICE_FOLD_AVERAGE_GAP_DB => Self::Left,
            (Self::Right, None) if gap <= -VOICE_FOLD_AVERAGE_GAP_DB => Self::Right,
            _ => Self::Average,
        }
    }
}

/// Plan 200 A1: the microphone's stereo-to-voice fold, decided per block
/// rather than per sample. The old per-sample rule treated any sample under
/// 1e-5 as a "silent channel", so the noise on the unused input of a
/// two-input interface flipped every sample between the full mic and half
/// the mic (signal-dependent distortion), and a true stereo mic jumped at
/// every zero crossing. Each block now measures both channels' mean-square
/// energy, smooths it with a ~150 ms one-pole, and picks the weights:
/// average within 20 dB, the louder channel alone past a 20 dB gap (back to
/// averaging under 12 dB), and average when both are under -110 dBFS. A mode
/// change crossfades linearly across the block, so it never clicks.
///
/// `Copy` on purpose: a writer that re-renders a chunk plans it once and
/// re-applies the same [`FoldPlan`].
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VoiceFold {
    /// Smoothed mean-square energy of channels 0 and 1; `None` until the
    /// first block, which sets it directly so a new stream decides at once.
    energy: Option<[f64; 2]>,
    mode: FoldMode,
}

impl VoiceFold {
    /// Measures one block of interleaved PCM, advances the detector and
    /// returns the weights to fold that block with. One pass, no allocation
    /// (it runs on the CoreAudio callback).
    pub(crate) fn plan(&mut self, input: &[f32], source_channels: usize) -> FoldPlan {
        let steady = FoldPlan {
            from: self.mode,
            to: self.mode,
        };
        if source_channels < 2 {
            return steady;
        }
        let frames = input.len() / source_channels;
        if frames == 0 {
            return steady;
        }
        let mut sums = [0.0_f64; 2];
        for frame in input.chunks_exact(source_channels) {
            sums[0] += f64::from(frame[0]) * f64::from(frame[0]);
            sums[1] += f64::from(frame[1]) * f64::from(frame[1]);
        }
        let block = sums.map(|sum| sum / frames as f64);
        if !block.iter().all(|energy| energy.is_finite()) {
            return steady;
        }
        let (energy, from) = match self.energy {
            None => (block, None),
            Some(previous) => {
                let alpha = 1.0
                    - (-(frames as f64)
                        / (VOICE_FOLD_SMOOTHING_SECONDS * f64::from(NATIVE_AUDIO_SAMPLE_RATE)))
                    .exp();
                (
                    [
                        previous[0] + (block[0] - previous[0]) * alpha,
                        previous[1] + (block[1] - previous[1]) * alpha,
                    ],
                    Some(self.mode),
                )
            }
        };
        self.energy = Some(energy);
        self.mode = self.mode.next(energy);
        FoldPlan {
            from: from.unwrap_or(self.mode),
            to: self.mode,
        }
    }
}

/// One block's fold: a linear crossfade from the previous block's weights to
/// this block's. Steady blocks fold exactly (no crossfade arithmetic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FoldPlan {
    from: FoldMode,
    to: FoldMode,
}

impl FoldPlan {
    /// The fold of one block, decided from that block alone.
    #[cfg(test)]
    pub(crate) fn one_shot(input: &[f32], source_channels: usize) -> Self {
        VoiceFold::default().plan(input, source_channels)
    }

    pub(crate) fn fold(self, left: f32, right: f32, frame_index: usize, frame_count: usize) -> f32 {
        if self.from == self.to {
            return match self.to {
                FoldMode::Average => (left + right) * 0.5,
                FoldMode::Left => left,
                FoldMode::Right => right,
            };
        }
        let (from_left, from_right) = self.from.weights();
        let (to_left, to_right) = self.to.weights();
        // Reaches the new weights on the block's last frame.
        let t = (frame_index + 1) as f32 / frame_count as f32;
        let left_weight = from_left + (to_left - from_left) * t;
        let right_weight = from_right + (to_right - from_right) * t;
        left * left_weight + right * right_weight
    }
}

/// Upper bound for CoreAudio input HAL latency compensation
/// (`kAudioDevicePropertyLatency` + `kAudioDevicePropertySafetyOffset` +
/// `kAudioStreamPropertyLatency`). Clamping guards against misreporting
/// virtual audio drivers while covering real USB, built-in, and Bluetooth
/// mics. A microphone whose sound is then too old for the session's mix is
/// placed later there, by what is missing (`MicrophoneRoom`).
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
const MAX_COREAUDIO_INPUT_HAL_LATENCY: Duration = Duration::from_millis(250);

/// CoreAudio input HAL latency components queried from the hardware device.
/// Only the macOS query builds it (tests use the duration helper), so test
/// builds on other hosts need the allow too.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CoreAudioInputHalLatency {
    device_latency_frames: u32,
    safety_offset_frames: u32,
    stream_latency_frames: u32,
    /// What the driver reports, for the log.
    reported: Duration,
    /// What a buffer is stamped back by: `reported`, within the bound.
    total: Duration,
}

/// Converts CoreAudio input HAL latency components (in frames at the device's
/// nominal `sample_rate_hz`) into the [`Duration`] the driver reports.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn coreaudio_input_hal_latency_duration(
    device_latency_frames: u32,
    safety_offset_frames: u32,
    stream_latency_frames: u32,
    sample_rate_hz: f64,
) -> Duration {
    if !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
        return Duration::ZERO;
    }
    let total_frames = u64::from(device_latency_frames)
        .saturating_add(u64::from(safety_offset_frames))
        .saturating_add(u64::from(stream_latency_frames));
    if total_frames == 0 {
        return Duration::ZERO;
    }
    Duration::try_from_secs_f64(total_frames as f64 / sample_rate_hz).unwrap_or(Duration::ZERO)
}

/// Backs out input HAL hardware latency from a callback arrival instant while
/// clamping safely so subtraction never underflows or exceeds the cap.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn compensate_capture_instant(callback_at: Instant, hal_latency: Duration) -> Instant {
    let clamped = hal_latency.min(MAX_COREAUDIO_INPUT_HAL_LATENCY);
    callback_at.checked_sub(clamped).unwrap_or(callback_at)
}

#[cfg(test)]
fn processed_capture_frame(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
    fold: &mut VoiceFold,
    timestamp_micros: u64,
) -> AudioFrame {
    processed_capture_frame_at(
        input,
        source_channels,
        settings,
        fold,
        timestamp_micros,
        Instant::now(),
    )
}

#[cfg(any(test, target_os = "macos", debug_assertions))]
fn processed_capture_frame_at(
    input: &[f32],
    source_channels: usize,
    settings: AudioProcessingSettings,
    fold: &mut VoiceFold,
    timestamp_micros: u64,
    captured_at: Instant,
) -> AudioFrame {
    let plan = fold.plan(input, source_channels);
    AudioFrame {
        timestamp_micros,
        captured_within: None,
        captured_at,
        sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
        channels: NATIVE_AUDIO_CHANNELS,
        samples: fold_interleaved_f32(input, source_channels, settings, plan, true),
    }
}

#[cfg(any(test, debug_assertions))]
fn processed_capture_frame_with_handle(
    input: &[f32],
    source_channels: usize,
    settings: &AudioProcessingSettingsHandle,
    fold: &mut VoiceFold,
    timestamp_micros: u64,
) -> AudioFrame {
    processed_capture_frame_with_handle_at(
        input,
        source_channels,
        settings,
        fold,
        timestamp_micros,
        Instant::now(),
    )
}

#[cfg(any(test, target_os = "macos", debug_assertions))]
fn processed_capture_frame_with_handle_at(
    input: &[f32],
    source_channels: usize,
    settings: &AudioProcessingSettingsHandle,
    fold: &mut VoiceFold,
    timestamp_micros: u64,
    captured_at: Instant,
) -> AudioFrame {
    processed_capture_frame_at(
        input,
        source_channels,
        settings.load(),
        fold,
        timestamp_micros,
        captured_at,
    )
}

#[cfg(all(test, unix))]
pub(crate) fn test_controlled_native_audio_source() -> (
    NativeAudioSource,
    mpsc::SyncSender<AudioFrame>,
    Arc<AudioCaptureStats>,
) {
    let (sender, receiver) = mpsc::sync_channel(AUDIO_RING_CAPACITY_PACKETS);
    let stats = Arc::new(AudioCaptureStats::default());
    let stop = Arc::new(AtomicBool::new(false));
    (
        NativeAudioSource {
            device_id: 42,
            device_name: "Test microphone".to_string(),
            receiver: Some(receiver),
            stats: stats.clone(),
            processing_settings: AudioProcessingSettingsHandle::new(
                AudioProcessingSettings::default(),
            ),
            stop,
            stop_on_drop: true,
            #[cfg(debug_assertions)]
            caption_contract_test_injector: None,
            #[cfg(debug_assertions)]
            caption_contract_test_producer: None,
            #[cfg(target_os = "macos")]
            audio_unit: None,
        },
        sender,
        stats,
    )
}

/// Test seam: a hardware-free native source (the caption-contract producer)
/// for warm-microphone and handoff tests.
#[cfg(test)]
pub(crate) fn test_native_audio_source(settings: AudioProcessingSettings) -> NativeAudioSource {
    start_caption_contract_test_audio_source(settings).expect("test audio source starts")
}

#[cfg(test)]
fn start_caption_contract_test_audio_source(
    settings: AudioProcessingSettings,
) -> Result<NativeAudioSource> {
    start_contract_test_audio_source(settings, CAPTION_CONTRACT_TEST_DEVICE_ID, false)
}

/// Plan 279 M8: the synthetic microphone at `at` while the fixture cameras
/// clap: a click at each clap, silence between.
#[cfg(debug_assertions)]
fn fixture_click(at: Instant) -> f32 {
    let since = crate::camera_fixture::since_clap(at).as_secs_f32();
    0.6 * (-since / 0.006).exp() * (since * 3_000.0 * std::f32::consts::TAU).cos()
}

#[cfg(debug_assertions)]
// Rust 1.99 renames fetch_update to try_update; release builds still use 1.98.
#[allow(deprecated)]
fn start_contract_test_audio_source(
    settings: AudioProcessingSettings,
    device_id: u32,
    continuous_tone: bool,
) -> Result<NativeAudioSource> {
    let fixture_pcm = fixture_pcm::load_from_env()?;
    let room_fixture_hz = room_microphone_fixture_hz();
    let (sender, receiver) = mpsc::sync_channel(AUDIO_RING_CAPACITY_PACKETS);
    let stats = Arc::new(AudioCaptureStats::default());
    let processing_settings = AudioProcessingSettingsHandle::new(settings);
    let stop = Arc::new(AtomicBool::new(false));
    let injector = CaptionContractTestAudioInjector {
        raw_peak_bits: Arc::new(AtomicU64::new(0)),
        fixture_cursor: Arc::new(AtomicU64::new(0)),
        packets_remaining: Arc::new(AtomicU64::new(0)),
        packets_generated: Arc::new(AtomicU64::new(0)),
        injection_active: Arc::new(AtomicBool::new(false)),
        source_disconnect_requested: Arc::new(AtomicBool::new(false)),
        stop: stop.clone(),
    };

    let producer_stats = stats.clone();
    let producer_stop = stop.clone();
    let producer_injector = injector.clone();
    let producer = thread::spawn(move || {
        const SOURCE_CHANNELS: usize = 2;
        let samples_per_channel = (u64::from(NATIVE_AUDIO_SAMPLE_RATE)
            * CAPTION_CONTRACT_TEST_PACKET_MS
            / 1_000) as usize;
        let fixture_started = Instant::now();
        let mut clock = fixture_clock::FixtureAudioClock::new(fixture_started);
        let raw_settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let mut voice_fold = VoiceFold::default();

        while !producer_stop.load(Ordering::Acquire)
            && !producer_injector
                .source_disconnect_requested
                .load(Ordering::Acquire)
        {
            if let Some(wait) = clock.deadline().checked_duration_since(Instant::now()) {
                thread::sleep(wait);
            }
            let timing = clock.next_packet(Instant::now());
            if timing.skipped_frames > 0 {
                producer_stats.record_dropped_frames(timing.skipped_frames);
                tracing::warn!(
                    skipped_frames = timing.skipped_frames,
                    "Debug synthetic microphone skipped expired samples after scheduler stall"
                );
            }
            let frame_cursor = timing.frame_cursor;
            let inject_tone = producer_injector
                .packets_remaining
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                    (remaining > 0).then(|| remaining - 1)
                })
                .is_ok();
            let raw_peak = if inject_tone {
                f32::from_bits(producer_injector.raw_peak_bits.load(Ordering::Acquire) as u32)
            } else if continuous_tone {
                0.12
            } else {
                0.0
            };
            let fixture_offset = if inject_tone {
                producer_injector
                    .fixture_cursor
                    .fetch_add(samples_per_channel as u64, Ordering::AcqRel)
                    as usize
            } else {
                0
            };
            let mut input = Vec::with_capacity(samples_per_channel * SOURCE_CHANNELS);
            let clicks = !inject_tone && crate::camera_fixture::fixtures_clap();
            for sample_index in 0..samples_per_channel {
                if clicks {
                    // `captured_at` is the packet's end.
                    let before_end = (samples_per_channel - sample_index) as f64;
                    let before_end =
                        Duration::from_secs_f64(before_end / f64::from(NATIVE_AUDIO_SAMPLE_RATE));
                    let at = timing.captured_at.checked_sub(before_end);
                    let sample = fixture_click(at.unwrap_or(timing.captured_at));
                    input.extend_from_slice(&[sample, sample]);
                    continue;
                }
                let absolute = frame_cursor as usize + sample_index;
                let frequency = if device_id == CAPTION_CONTRACT_TEST_DEVICE_ID {
                    440.0
                } else {
                    880.0
                };
                let phase = absolute as f32 * frequency * std::f32::consts::TAU
                    / NATIVE_AUDIO_SAMPLE_RATE as f32;
                let sample = if let Some(pcm) = fixture_pcm.as_ref().filter(|_| inject_tone) {
                    pcm[(fixture_offset + sample_index) % pcm.len()] * raw_peak
                } else if let Some(hz) = room_fixture_hz.filter(|_| !inject_tone) {
                    room_microphone_fixture_sample(absolute as u64, hz)
                } else {
                    phase.sin() * raw_peak
                };
                input.extend_from_slice(&[sample, sample]);
            }
            let mut frame = processed_capture_frame_with_handle(
                &input,
                SOURCE_CHANNELS,
                &raw_settings,
                &mut voice_fold,
                timestamp_for_frame(frame_cursor),
            );
            frame.captured_at = timing.captured_at;
            let frame_count = frame.frame_count() as u64;
            producer_stats.record_captured_frames(frame_count);

            match sender.try_send(frame) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(frame)) => {
                    producer_stats.record_dropped_frames(frame.frame_count() as u64);
                }
                Err(mpsc::TrySendError::Disconnected(_)) => break,
            }
            if inject_tone {
                producer_injector
                    .packets_generated
                    .fetch_add(1, Ordering::Release);
            }
        }
        tracing::info!(
            produced_frames = producer_stats.captured_frames(),
            dropped_frames = producer_stats.dropped_frames(),
            elapsed_ms = fixture_started.elapsed().as_millis(),
            "Debug synthetic microphone producer stopped"
        );
    });

    Ok(NativeAudioSource {
        device_id,
        device_name: if continuous_tone {
            format!(
                "Live source switch fixture {}",
                if device_id == CAPTION_CONTRACT_TEST_DEVICE_ID {
                    "A"
                } else {
                    "B"
                }
            )
        } else {
            "Caption contract test microphone".into()
        },
        receiver: Some(receiver),
        stats,
        processing_settings,
        stop,
        stop_on_drop: true,
        caption_contract_test_injector: Some(injector),
        caption_contract_test_producer: Some(producer),
        #[cfg(target_os = "macos")]
        audio_unit: None,
    })
}

#[cfg(test)]
fn fake_pcm_frames(frame_count: usize, chunk_frames: usize, frequency_hz: f32) -> Vec<AudioFrame> {
    let mut frames = Vec::new();
    let mut produced = 0usize;

    while produced < frame_count {
        let current_frames = chunk_frames.min(frame_count - produced);
        let mut samples = Vec::with_capacity(current_frames * usize::from(NATIVE_AUDIO_CHANNELS));
        for frame_offset in 0..current_frames {
            let phase = ((produced + frame_offset) as f32 * frequency_hz * std::f32::consts::TAU)
                / NATIVE_AUDIO_SAMPLE_RATE as f32;
            let sample = phase.sin() * 0.25;
            samples.push(sample);
            samples.push(sample);
        }
        frames.push(AudioFrame {
            timestamp_micros: timestamp_for_frame(produced as u64),
            captured_within: None,
            captured_at: Instant::now(),
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples,
        });
        produced += current_frames;
    }

    frames
}

/// Plan 200 A3: the Health code for a microphone whose device runs at
/// another rate than the 48 kHz Videorc records at.
pub(crate) const MICROPHONE_SAMPLE_RATE_CODE: &str = "audio-input-sample-rate";

/// Plan 200 A3: what Health says when a microphone's device runs at a rate
/// other than 48 kHz, or `None` at 48 kHz (or an unreadable rate). The
/// input asks for 48 kHz without resampling, so such a device is either
/// refused or recorded at the wrong rate; the fix is the device's own rate.
pub(crate) fn microphone_sample_rate_warning(
    device_name: &str,
    device_rate: f64,
) -> Option<String> {
    if !device_rate.is_finite()
        || device_rate <= 0.0
        || (device_rate - f64::from(NATIVE_AUDIO_SAMPLE_RATE)).abs() < 0.5
    {
        return None;
    }
    Some(format!(
        "{device_name} runs at {}. Set it to 48 kHz in Audio MIDI Setup for the best recording.",
        kilohertz_label(device_rate)
    ))
}

/// Plan 200 A3: why the 48 kHz client format was refused. On a device that
/// runs at another rate the plain-words rate warning leads; CoreAudio's own
/// error always follows, so a permission or busy-device cause stays visible
/// (and `permission_or_unavailable` still reads it).
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn stream_format_failure_message(
    device_name: &str,
    rate_warning: Option<&str>,
    underlying: &str,
) -> String {
    match rate_warning {
        Some(warning) => format!("{warning} ({underlying})"),
        None => format!("Could not set CoreAudio stream format for {device_name}: {underlying}"),
    }
}

/// `44100.0` → `44.1 kHz`, `96000.0` → `96 kHz`.
fn kilohertz_label(rate: f64) -> String {
    let label = format!("{:.2}", rate / 1_000.0);
    let label = label.trim_end_matches('0').trim_end_matches('.');
    format!("{label} kHz")
}

pub(crate) fn db_to_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

pub(crate) fn amplitude_to_db(amplitude: f32) -> f32 {
    if amplitude <= f32::EPSILON {
        -90.0
    } else {
        20.0 * amplitude.log10()
    }
}

pub(crate) fn db_to_level(db: f32) -> f64 {
    f64::from(((db + 60.0) / 60.0).clamp(0.0, 1.0))
}

// Only the macOS source, the debug contract source and tests read it.
#[cfg_attr(
    not(any(target_os = "macos", debug_assertions, test)),
    allow(dead_code)
)]
fn timestamp_for_frame(frame_cursor: u64) -> u64 {
    frame_cursor.saturating_mul(1_000_000) / u64::from(NATIVE_AUDIO_SAMPLE_RATE)
}

// The Linux device ids (Pulse mics, V4L2 cameras) compile everywhere so a
// stored id parses on any platform; only Windows and Linux build ids.
#[cfg_attr(
    not(any(test, target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

pub(crate) fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }

    value
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let high = char::from(pair[0]).to_digit(16)?;
            let low = char::from(pair[1]).to_digit(16)?;
            Some(((high << 4) | low) as u8)
        })
        .collect()
}

fn permission_or_unavailable(message: &str) -> AudioMeterStatus {
    let lower = message.to_lowercase();
    if lower.contains("permission") || lower.contains("unauthor") {
        AudioMeterStatus::PermissionRequired
    } else {
        AudioMeterStatus::Unavailable
    }
}

fn unavailable_microphone(id: &str, name: &str, detail: &str) -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
        id: id.to_string(),
        name: name.to_string(),
        kind: DeviceKind::Microphone,
        status: DeviceStatus::Unavailable,
        detail: Some(detail.to_string()),
        width: None,
        height: None,
    }
}

#[cfg(target_os = "macos")]
fn platform_unavailable_microphone(detail: &str) -> Device {
    unavailable_microphone(
        "microphone:coreaudio-unavailable",
        "Native microphone capture",
        detail,
    )
}

#[cfg(target_os = "windows")]
fn platform_unavailable_microphone(detail: &str) -> Device {
    unavailable_microphone(
        "microphone:windows-mediafoundation-unavailable",
        "Microphone",
        detail,
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_unavailable_microphone(detail: &str) -> Device {
    unavailable_microphone("microphone:unsupported-platform", "Microphone", detail)
}

#[cfg(target_os = "macos")]
fn start_platform_audio_source(
    device_id: u32,
    settings: AudioProcessingSettings,
) -> Result<NativeAudioSource> {
    use coreaudio::audio_unit::audio_format::LinearPcmFlags;
    use coreaudio::audio_unit::macos_helpers::{audio_unit_from_device_id, get_device_name};
    use coreaudio::audio_unit::render_callback::{self, data};
    use coreaudio::audio_unit::{Element, SampleFormat, Scope, StreamFormat};
    use std::sync::mpsc::TrySendError;

    let device_name =
        get_device_name(device_id).unwrap_or_else(|_| format!("CoreAudio device {device_id}"));
    let mut audio_unit = audio_unit_from_device_id(device_id, true)
        .with_context(|| format!("Could not open CoreAudio input device {device_name}"))?;

    // Plan 200 A3: the client format below asks for 48 kHz and the input
    // does not resample, so read the device's own rate first.
    let device_rate = coreaudio_input_device_sample_rate(&audio_unit);
    let rate_warning =
        device_rate.and_then(|rate| microphone_sample_rate_warning(&device_name, rate));
    if let Some(warning) = rate_warning.as_deref() {
        tracing::warn!(
            device = %device_name,
            device_rate = device_rate.unwrap_or_default(),
            "{warning}"
        );
    }

    let stream_format = StreamFormat {
        sample_rate: f64::from(NATIVE_AUDIO_SAMPLE_RATE),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
        channels: u32::from(NATIVE_AUDIO_CHANNELS),
    };
    // A device the 48 kHz client format is refused on says why in plain
    // words, and keeps CoreAudio's own error beside it.
    audio_unit
        .set_stream_format(stream_format, Scope::Output, Element::Input)
        .map_err(|error| {
            anyhow::anyhow!(stream_format_failure_message(
                &device_name,
                rate_warning.as_deref(),
                &error.to_string(),
            ))
        })?;

    let (sender, receiver) = mpsc::sync_channel(AUDIO_RING_CAPACITY_PACKETS);
    let stats = Arc::new(AudioCaptureStats::default());
    if let Some(rate) = device_rate {
        stats.record_device_sample_rate(rate);
    }
    let callback_stats = stats.clone();
    let processing_settings = AudioProcessingSettingsHandle::new(settings);
    let callback_processing_settings =
        AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
    let stop = Arc::new(AtomicBool::new(false));
    let callback_stop = stop.clone();
    let mut frame_cursor = 0_u64;
    // Plan 200 A1: the fold keeps its level detector across callbacks.
    let mut voice_fold = VoiceFold::default();

    let hal_latency = coreaudio_input_hal_latency(
        device_id,
        device_rate.unwrap_or(f64::from(NATIVE_AUDIO_SAMPLE_RATE)),
    );
    tracing::info!(
        device = %device_name,
        device_latency_frames = hal_latency.device_latency_frames,
        safety_offset_frames = hal_latency.safety_offset_frames,
        stream_latency_frames = hal_latency.stream_latency_frames,
        reported_latency_ms = hal_latency.reported.as_millis() as u64,
        hal_latency_ms = hal_latency.total.as_millis() as u64,
        cut_to_bound = hal_latency.reported > hal_latency.total,
        "CoreAudio input HAL latency queried"
    );
    let callback_hal_latency = hal_latency.total;

    type Args = render_callback::Args<data::Interleaved<f32>>;
    audio_unit
        .set_input_callback(move |args: Args| {
            if callback_stop.load(Ordering::Relaxed) {
                return Ok(());
            }

            let captured_at = compensate_capture_instant(Instant::now(), callback_hal_latency);

            // Normalize device channels here; session gain/mute are applied
            // at the continuous bus output so queued PCM cannot retain stale
            // pre-mute controls during a device change.
            let frame = processed_capture_frame_with_handle_at(
                args.data.buffer,
                args.data.channels,
                &callback_processing_settings,
                &mut voice_fold,
                timestamp_for_frame(frame_cursor),
                captured_at,
            );
            let frame_count = frame.samples.len() / usize::from(NATIVE_AUDIO_CHANNELS);
            frame_cursor = frame_cursor.saturating_add(frame_count as u64);
            callback_stats.record_captured_frames(frame_count as u64);
            callback_stats.record_hand_over_age(callback_hal_latency + frame.duration());
            // Plan 092: the standby meter's window. One pass, no allocation.
            let (peak, sum_squares) = frame
                .samples
                .iter()
                .fold((0.0_f32, 0.0_f32), |(peak, sum), sample| {
                    (peak.max(sample.abs()), sum + sample * sample)
                });
            if !frame.samples.is_empty() {
                let rms = (sum_squares / frame.samples.len() as f32).sqrt();
                callback_stats.record_level_window(peak, rms);
            }

            match sender.try_send(frame) {
                Ok(()) => {}
                Err(TrySendError::Full(frame)) => {
                    callback_stats.record_dropped_frames(frame.frame_count() as u64);
                }
                Err(TrySendError::Disconnected(_)) => {}
            }

            Ok(())
        })
        .with_context(|| {
            format!("Could not register CoreAudio input callback for {device_name}")
        })?;

    audio_unit
        .start()
        .with_context(|| format!("Could not start CoreAudio input device {device_name}"))?;

    Ok(NativeAudioSource {
        device_id,
        device_name,
        receiver: Some(receiver),
        stats,
        processing_settings,
        stop,
        stop_on_drop: true,
        #[cfg(debug_assertions)]
        caption_contract_test_injector: None,
        #[cfg(debug_assertions)]
        caption_contract_test_producer: None,
        audio_unit: Some(audio_unit),
    })
}

/// Plan 200 A3: the input device's current sample rate, read from the device
/// side of the AUHAL (the input element's input scope carries the device's
/// nominal format) through the existing AudioUnit binding. `None` when
/// CoreAudio will not say.
#[cfg(target_os = "macos")]
fn coreaudio_input_device_sample_rate(
    audio_unit: &coreaudio::audio_unit::AudioUnit,
) -> Option<f64> {
    use coreaudio::audio_unit::{Element, Scope};
    /// `kAudioUnitProperty_SampleRate` (AudioUnitProperties.h), a Float64.
    const AUDIO_UNIT_PROPERTY_SAMPLE_RATE: u32 = 2;
    audio_unit
        .stream_format(Scope::Input, Element::Input)
        .map(|format| format.sample_rate)
        .or_else(|_| {
            audio_unit.get_property::<f64>(
                AUDIO_UNIT_PROPERTY_SAMPLE_RATE,
                Scope::Input,
                Element::Input,
            )
        })
        .ok()
        .filter(|rate| rate.is_finite() && *rate > 0.0)
}

#[cfg(target_os = "macos")]
fn coreaudio_u32_property(object_id: u32, selector: u32, scope: u32) -> Option<u32> {
    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectPropertyAddress, kAudioObjectPropertyElementMain,
    };
    use std::ptr::NonNull;

    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `address`, `size`, and `value` live across the call, `ioDataSize`
    // receives a mutable `u32` pointer, and the queried CoreAudio property
    // writes one `UInt32` (frame count).
    let status = unsafe {
        AudioObjectGetPropertyData(
            object_id,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size == std::mem::size_of::<u32>() as u32).then_some(value)
}

#[cfg(target_os = "macos")]
fn coreaudio_first_input_stream_latency_frames(device_id: u32) -> u32 {
    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
        AudioObjectPropertyAddress, kAudioDevicePropertyStreams, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
        kAudioStreamPropertyLatency,
    };
    use std::ptr::NonNull;

    let address = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyStreams,
        mScope: kAudioObjectPropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    // SAFETY: `address` and `size` live across the CoreAudio size query.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device_id,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    let elem_size = std::mem::size_of::<AudioObjectID>();
    if status != 0 || size == 0 || !(size as usize).is_multiple_of(elem_size) {
        return 0;
    }
    let count = size as usize / elem_size;
    let mut streams = vec![0_u32 as AudioObjectID; count];
    // SAFETY: `streams` has `count * sizeof(AudioObjectID) == size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::new(streams.as_mut_ptr())
                .expect("non-empty Vec has non-null pointer")
                .cast(),
        )
    };
    if status != 0 || (size as usize) < elem_size {
        return 0;
    }
    streams
        .first()
        .and_then(|&stream_id| {
            coreaudio_u32_property(
                stream_id,
                kAudioStreamPropertyLatency,
                kAudioObjectPropertyScopeGlobal,
            )
        })
        .unwrap_or(0)
}

/// Queries `kAudioDevicePropertyLatency`, `kAudioDevicePropertySafetyOffset`,
/// and the first input stream's `kAudioStreamPropertyLatency` for a CoreAudio
/// input device: the sum as reported, and clamped for stamping.
#[cfg(target_os = "macos")]
fn coreaudio_input_hal_latency(device_id: u32, sample_rate_hz: f64) -> CoreAudioInputHalLatency {
    use objc2_core_audio::{
        kAudioDevicePropertyLatency, kAudioDevicePropertySafetyOffset,
        kAudioObjectPropertyScopeInput,
    };

    let device_latency_frames = coreaudio_u32_property(
        device_id,
        kAudioDevicePropertyLatency,
        kAudioObjectPropertyScopeInput,
    )
    .unwrap_or(0);
    let safety_offset_frames = coreaudio_u32_property(
        device_id,
        kAudioDevicePropertySafetyOffset,
        kAudioObjectPropertyScopeInput,
    )
    .unwrap_or(0);
    let stream_latency_frames = coreaudio_first_input_stream_latency_frames(device_id);
    let reported = coreaudio_input_hal_latency_duration(
        device_latency_frames,
        safety_offset_frames,
        stream_latency_frames,
        sample_rate_hz,
    );
    CoreAudioInputHalLatency {
        device_latency_frames,
        safety_offset_frames,
        stream_latency_frames,
        reported,
        total: reported.min(MAX_COREAUDIO_INPUT_HAL_LATENCY),
    }
}

#[cfg(not(target_os = "macos"))]
fn start_platform_audio_source(
    _device_id: u32,
    _settings: AudioProcessingSettings,
) -> Result<NativeAudioSource> {
    // The live meter samples the native capture ring, which only the CoreAudio
    // backend fills today. Recording audio on Windows still works (the dshow
    // mic leg runs inside ffmpeg, not this path) — only the in-app level meter
    // is pending its own Windows capture source. Phrase it as a not-yet, not a
    // macOS-only defect, so the mic UI does not read as broken. Must NOT
    // contain "permission"/"unauthor" (permission_or_unavailable keys on that).
    bail!("Live microphone metering is not available on this platform yet.");
}

#[cfg(target_os = "windows")]
mod windows_native {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_AUDCAP_GUID,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_AUDCAP_SYMBOLIC_LINK, MF_VERSION, MFCreateAttributes,
        MFEnumDeviceSources, MFSTARTUP_FULL, MFShutdown, MFStartup,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::GUID;

    pub fn list_platform_microphones() -> windows::core::Result<Vec<Device>> {
        let mut devices = list_media_foundation_microphones()?;
        if devices.is_empty() {
            devices.push(unavailable_microphone(
                "microphone:windows-mediafoundation-missing",
                "Microphone",
                "MediaFoundation did not report any audio capture devices.",
            ));
        }
        Ok(devices)
    }

    fn list_media_foundation_microphones() -> windows::core::Result<Vec<Device>> {
        let _media_foundation = MediaFoundationSession::start()?;
        let mut attributes = None;
        unsafe { MFCreateAttributes(&mut attributes, 1)? };
        let attributes =
            attributes.expect("MFCreateAttributes returned success without attributes");
        unsafe {
            attributes.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_AUDCAP_GUID,
            )?
        };

        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        unsafe { MFEnumDeviceSources(&attributes, &mut activates, &mut count)? };

        let mut devices = Vec::new();
        for index in 0..count {
            let activate = unsafe { activates.add(index as usize).read() };
            if let Some(activate) = activate {
                devices.push(device_from_activate(&activate, index));
            }
        }
        unsafe { CoTaskMemFree(Some(activates.cast())) };

        Ok(devices)
    }

    fn device_from_activate(activate: &IMFActivate, index: u32) -> Device {
        let friendly_name = mf_string(activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
            .unwrap_or_else(|| format!("Microphone {}", index + 1));
        let symbolic_link = mf_string(
            activate,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_AUDCAP_SYMBOLIC_LINK,
        );
        // Same trap as the Windows camera path (camera_capture.rs): dshow's
        // selector is the DirectShow FRIENDLY NAME (`audio=Microphone (...)`),
        // not the MediaFoundation MMDEVAPI symbolic link. Encoding
        // `@\\?\SWD#MMDEVAPI#...` into the device id made FFmpeg exit
        // immediately at session start with:
        //   Could not find audio only device with name [@\\?\SWD#MMDEVAPI#...]
        //   Error opening input files: I/O error
        //   FFmpeg exited with exit code: 0xfffffffb
        // which the user sees as "recording starts then stops". Keep the
        // symbolic link in detail for support bundles only.
        let capture_name = friendly_name.clone();
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: windows_dshow_microphone_device_id(&capture_name),
            name: friendly_name.clone(),
            kind: DeviceKind::Microphone,
            status: DeviceStatus::Available,
            detail: Some(windows_media_foundation_microphone_detail(
                &friendly_name,
                symbolic_link
                    .as_deref()
                    .map(|link| format!("@{link}"))
                    .as_deref()
                    .unwrap_or(&capture_name),
            )),
            width: None,
            height: None,
        }
    }

    fn mf_string(activate: &IMFActivate, key: &GUID) -> Option<String> {
        let len = unsafe { activate.GetStringLength(key).ok()? };
        if len == 0 {
            return None;
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let mut written = 0;
        unsafe {
            activate
                .GetString(key, &mut buffer, Some(&mut written))
                .ok()?;
        }
        utf16_z(&buffer[..written as usize])
    }

    struct MediaFoundationSession;

    impl MediaFoundationSession {
        fn start() -> windows::core::Result<Self> {
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
            Ok(Self)
        }
    }

    impl Drop for MediaFoundationSession {
        fn drop(&mut self) {
            let _ = unsafe { MFShutdown() };
        }
    }
}

/// `kAudioDevicePropertyDeviceUID`: the identity of a CoreAudio device that
/// survives a new `AudioDeviceID` (plan 254 S7). `None` when CoreAudio does
/// not answer it.
#[cfg(target_os = "macos")]
fn coreaudio_device_uid(device_id: u32) -> Option<String> {
    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectPropertyAddress, kAudioDevicePropertyDeviceUID,
        kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    };
    use objc2_core_foundation::{CFRetained, CFString};
    use std::ptr::NonNull;

    let address = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyDeviceUID,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut uid: *const CFString = std::ptr::null();
    let size = std::mem::size_of::<*const CFString>() as u32;
    // SAFETY: the address, the size and the out pointer live across the
    // call, and the property is one `CFStringRef` the caller owns (the
    // "Get" rule of `AudioObjectGetPropertyData` for CF properties).
    let uid = unsafe {
        let status = AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&size),
            NonNull::from(&mut uid).cast(),
        );
        if status != 0 {
            return None;
        }
        CFRetained::from_raw(NonNull::new(uid.cast_mut())?)
    };
    Some(uid.to_string()).filter(|uid| !uid.is_empty())
}

/// CoreAudio's input devices as it names them now: id, UID and name. Every
/// answer is remembered (`microphone_identity`), so a saved id that drifts
/// is still resolved to its device (plan 254 S7).
#[cfg(target_os = "macos")]
pub(crate) fn list_native_microphone_identities()
-> Result<Vec<crate::microphone_identity::MicrophoneIdentity>> {
    use coreaudio::audio_unit::Scope;
    use coreaudio::audio_unit::macos_helpers::{
        get_audio_device_ids_for_scope, get_audio_device_supports_scope, get_device_name,
    };

    let mut devices = Vec::new();
    for device_id in get_audio_device_ids_for_scope(Scope::Input)? {
        if !get_audio_device_supports_scope(device_id, Scope::Input).unwrap_or(false) {
            continue;
        }
        devices.push(crate::microphone_identity::MicrophoneIdentity {
            device_id,
            uid: coreaudio_device_uid(device_id),
            name: get_device_name(device_id)
                .unwrap_or_else(|_| format!("CoreAudio device {device_id}")),
        });
    }
    Ok(devices)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn list_native_microphone_identities()
-> Result<Vec<crate::microphone_identity::MicrophoneIdentity>> {
    bail!("CoreAudio microphones exist only on macOS")
}

#[cfg(target_os = "macos")]
fn list_platform_microphones() -> Result<Vec<Device>> {
    use coreaudio::audio_unit::macos_helpers::get_default_device_id;

    let default_input = get_default_device_id(true);
    let identities = list_native_microphone_identities()?;
    crate::microphone_identity::observe(&identities);
    let mut devices = Vec::new();

    for identity in identities {
        let device_id = identity.device_id;
        let is_default = default_input == Some(device_id);
        devices.push(Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: format!("microphone:coreaudio:{device_id}"),
            name: identity.name,
            kind: DeviceKind::Microphone,
            status: DeviceStatus::Available,
            detail: Some(if is_default {
                "Native CoreAudio input · default".to_string()
            } else {
                "Native CoreAudio input".to_string()
            }),
            width: None,
            height: None,
        });
    }

    if devices.is_empty() {
        bail!("CoreAudio did not report any input devices");
    }

    devices.sort_by_key(|device| {
        if device
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("default"))
        {
            (0, device.name.clone())
        } else {
            (1, device.name.clone())
        }
    });
    Ok(devices)
}

#[cfg(target_os = "windows")]
fn list_platform_microphones() -> Result<Vec<Device>> {
    windows_native::list_platform_microphones()
        .context("MediaFoundation microphone discovery failed")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn list_platform_microphones() -> Result<Vec<Device>> {
    bail!("Native microphone discovery is only implemented on macOS/Windows")
}

#[cfg(any(test, target_os = "windows"))]
fn windows_media_foundation_microphone_detail(friendly_name: &str, capture_name: &str) -> String {
    if capture_name == friendly_name {
        format!("Windows MediaFoundation microphone. Recording uses dshow device `{capture_name}`.")
    } else {
        format!(
            "Windows MediaFoundation microphone `{friendly_name}`. Recording uses dshow device `{capture_name}`."
        )
    }
}

#[cfg(any(test, target_os = "windows"))]
fn utf16_z(value: &[u16]) -> Option<String> {
    let len = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    let text = String::from_utf16_lossy(&value[..len]);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn test_fifo_path(label: &str) -> PathBuf {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        std::env::temp_dir().join(format!(
            "videorc-audio-{label}-{}-{}.f32le",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[cfg(unix)]
    fn test_native_audio_source() -> (
        NativeAudioSource,
        mpsc::SyncSender<AudioFrame>,
        Arc<AudioCaptureStats>,
    ) {
        test_controlled_native_audio_source()
    }

    #[cfg(unix)]
    fn start_fifo_drain(path: &Path) -> thread::JoinHandle<Vec<u8>> {
        let path = path.to_path_buf();
        thread::spawn(move || {
            use std::io::Read;

            let mut file = File::open(path).expect("test FIFO reader opens");
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .expect("test FIFO reader drains");
            bytes
        })
    }

    #[cfg(unix)]
    fn wait_for_input_state(session: &NativeAudioCaptureSession, expected: NativeAudioInputState) {
        wait_for_input_state_within(session, expected, Duration::from_secs(2));
    }

    #[cfg(unix)]
    fn wait_for_input_state_within(
        session: &NativeAudioCaptureSession,
        expected: NativeAudioInputState,
        within: Duration,
    ) {
        let deadline = Instant::now() + within;
        while session.input_state() != expected && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(session.input_state(), expected);
    }

    #[cfg(unix)]
    fn frame(samples: usize) -> AudioFrame {
        static CLOCK: OnceLock<Instant> = OnceLock::new();
        let now = Instant::now();
        let anchor = CLOCK.get_or_init(|| now);
        let mut frame = frame_at(now, samples);
        frame.timestamp_micros = now.saturating_duration_since(*anchor).as_micros() as u64;
        frame
    }

    #[cfg(unix)]
    fn prime_test_source(
        session: &NativeAudioCaptureSession,
        sender: &mpsc::SyncSender<AudioFrame>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(1);
        while session.input_state() == NativeAudioInputState::Starting && Instant::now() < deadline
        {
            let _ = sender.try_send(frame(480));
            thread::sleep(Duration::from_millis(10));
        }
        wait_for_input_state(session, NativeAudioInputState::Live);
    }

    #[cfg(unix)]
    fn frame_at(captured_at: Instant, samples: usize) -> AudioFrame {
        AudioFrame {
            timestamp_micros: 0,
            captured_within: None,
            captured_at,
            sample_rate: NATIVE_AUDIO_SAMPLE_RATE,
            channels: NATIVE_AUDIO_CHANNELS,
            samples: vec![0.0; samples * NATIVE_AUDIO_CHANNELS as usize],
        }
    }

    #[test]
    fn audio_capture_coverage_flags_real_time_vs_stalled_capture() {
        // Below warmup: not enough signal yet.
        assert_eq!(audio_capture_coverage(48_000, 1.0, 48_000), None);
        // Full real-time capture over 4s ≈ 1.0 coverage.
        let full = audio_capture_coverage(4 * 48_000, 4.0, 48_000).unwrap();
        assert!((full - 1.0).abs() < 1e-6, "full coverage {full}");
        // Mic delivered only half the expected samples → a clear gap.
        let stalled = audio_capture_coverage(2 * 48_000, 4.0, 48_000).unwrap();
        assert!((stalled - 0.5).abs() < 1e-6, "stalled coverage {stalled}");
        // Zero sample rate is undefined.
        assert_eq!(audio_capture_coverage(1000, 5.0, 0), None);
    }

    #[cfg(unix)]
    #[test]
    fn native_audio_producer_eof_is_source_loss_and_claims_one_event() {
        let path = test_fifo_path("source-eof");
        create_native_audio_fifo(&path).unwrap();
        let reader = start_fifo_drain(&path);
        let (source, sender, _stats) = test_native_audio_source();
        let session =
            attach_fifo_writer_with_stall_timeout(source, path, None, Duration::from_secs(1));
        prime_test_source(&session, &sender);

        sender.send(frame(480)).unwrap();
        drop(sender);
        wait_for_input_state(&session, NativeAudioInputState::SourceLost);

        assert!(session.source_loss_after_ms().is_some());
        assert!(session.claim_source_loss_event().is_some());
        assert_eq!(session.claim_source_loss_event(), None);
        let deadline = Instant::now() + Duration::from_secs(1);
        while session.status().sample_cursor < 4800 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(
            session.status().counters.generated_frames > 0,
            "EOF preserves the output with silence"
        );
        drop(session);
        assert!(!reader.join().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn native_audio_input_is_starting_until_fifo_is_ready() {
        let path = test_fifo_path("starting");
        create_native_audio_fifo(&path).unwrap();
        let (source, _sender, _stats) = test_native_audio_source();
        let session =
            attach_fifo_writer_with_stall_timeout(source, path, None, Duration::from_secs(1));

        assert_eq!(session.input_state(), NativeAudioInputState::Starting);
        session.request_stop();
        assert_eq!(session.input_state(), NativeAudioInputState::Stopped);
    }

    /// A brief callback gap keeps the take; a confirmed stall is terminal.
    ///
    /// The writer thread paces on the wall clock, so this test must not depend on
    /// how promptly it runs. Two things it used to depend on, and no longer does:
    ///
    /// - The stall timeout (and the gaps inside it) were 250 ms and 75 ms. A
    ///   runner that stalls the test thread, or the writer, for a few hundred ms
    ///   turned the "brief gap" into a confirmed stall. It is now 1 s with 100 ms
    ///   gaps, as the other source-loss tests use.
    /// - The test probed for the disconnect by sending a frame every 5 ms after
    ///   `SourceLost` appeared. Every probe is an *arrival*. When the late second
    ///   frame was refused by the timeline (behind the cursor: the writer was
    ///   delayed), the bus reported the non-terminal `TimelineRejected` loss (the
    ///   input stays open by design, plan 076), and the probing kept it open for
    ///   good: `got Ok(())` (Linux CI run 46223001492, #2601). The classification
    ///   itself is pinned without any clock by `microphone_loss_reason`'s tests in
    ///   session_audio.rs. Here nothing is sent while the bus gives the input up:
    ///   it must see a full stall timeout of silence, after which the loss is
    ///   terminal and the receiver is gone. A probe is sent only after that.
    #[cfg(unix)]
    #[test]
    fn brief_native_audio_gap_recovers_but_confirmed_stall_is_source_loss() {
        const STALL: Duration = Duration::from_secs(1);
        let path = test_fifo_path("source-stall");
        create_native_audio_fifo(&path).unwrap();
        let reader = start_fifo_drain(&path);
        let (source, sender, _stats) = test_native_audio_source();
        let session = attach_fifo_writer_with_stall_timeout(source, path, None, STALL);
        prime_test_source(&session, &sender);

        sender.send(frame(480)).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(session.input_state(), NativeAudioInputState::Live);
        sender.send(frame(480)).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            session.input_state(),
            NativeAudioInputState::Live,
            "a recoverable callback gap must not sacrifice the rest of the take"
        );

        // Silence from here on: the loss needs a whole stall timeout of it.
        wait_for_input_state_within(
            &session,
            NativeAudioInputState::SourceLost,
            Duration::from_secs(10),
        );
        assert!(session.source_loss_after_ms().unwrap() >= STALL.as_millis() as u64);
        let give_up = Instant::now() + Duration::from_secs(10);
        loop {
            // At least a full stall timeout without a frame, then one probe. A probe
            // is itself an arrival, so a probe that finds the input still open is
            // followed by another full silence (the writer was late), never by a
            // stream of probes.
            thread::sleep(STALL + Duration::from_millis(250));
            match sender.try_send(frame(480)) {
                Err(mpsc::TrySendError::Disconnected(_)) => break,
                Ok(()) | Err(mpsc::TrySendError::Full(_)) if Instant::now() < give_up => {}
                outcome => panic!("source loss must remain terminal, got {outcome:?}"),
            }
        }
        assert_eq!(
            session.input_state(),
            NativeAudioInputState::SourceLost,
            "a lost source stays lost"
        );
        drop(session);
        assert!(!reader.join().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn intentional_native_audio_stop_is_not_source_loss() {
        let path = test_fifo_path("intentional-stop");
        create_native_audio_fifo(&path).unwrap();
        let reader = start_fifo_drain(&path);
        let (source, sender, _stats) = test_native_audio_source();
        let session =
            attach_fifo_writer_with_stall_timeout(source, path, None, Duration::from_secs(1));
        prime_test_source(&session, &sender);

        session.request_stop();
        wait_for_input_state(&session, NativeAudioInputState::Stopped);
        assert_eq!(session.source_loss_after_ms(), None);
        assert_eq!(session.claim_source_loss_event(), None);
        drop(session);
        let _ = reader.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn native_audio_broken_pipe_is_downstream_closed_not_source_loss() {
        let path = test_fifo_path("broken-pipe");
        create_native_audio_fifo(&path).unwrap();
        let (reader_opened_sender, reader_opened_receiver) = mpsc::channel();
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            let file = File::open(reader_path).expect("test FIFO reader opens");
            reader_opened_sender.send(()).unwrap();
            drop(file);
        });
        let (source, sender, _stats) = test_native_audio_source();
        let session =
            attach_fifo_writer_with_stall_timeout(source, path, None, Duration::from_secs(1));
        reader_opened_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("reader opened before inducing EPIPE");
        reader.join().unwrap();

        sender.send(frame(480)).unwrap();
        wait_for_input_state(&session, NativeAudioInputState::DownstreamClosed);
        assert_eq!(session.source_loss_after_ms(), None);
        assert_eq!(session.claim_source_loss_event(), None);
    }

    #[cfg(all(unix, debug_assertions))]
    #[test]
    fn caption_contract_disconnect_uses_real_source_loss_path_idempotently() {
        let path = test_fifo_path("caption-disconnect");
        create_native_audio_fifo(&path).unwrap();
        let reader = start_fifo_drain(&path);
        let source = start_caption_contract_test_audio_source(AudioProcessingSettings::default())
            .expect("synthetic source starts");
        let session =
            attach_fifo_writer_with_stall_timeout(source, path, None, Duration::from_secs(1));
        wait_for_input_state(&session, NativeAudioInputState::Live);
        let injector = session
            .caption_contract_test_injector()
            .expect("caption contract source exposes its controller");
        let first_packet_deadline = Instant::now() + Duration::from_secs(1);
        while session.captured_frames() == 0 && Instant::now() < first_packet_deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let captured_before_disconnect = session.captured_frames();
        assert!(captured_before_disconnect > 0);

        assert!(injector.disconnect_source());
        assert!(!injector.disconnect_source());
        wait_for_input_state(&session, NativeAudioInputState::SourceLost);
        // Valid PCM queued before EOF may still be delivered in its original
        // interval. Once the bounded queue drains only generated silence grows.
        let loss_cursor = session.status().sample_cursor;
        let deadline = Instant::now() + Duration::from_secs(1);
        while session.status().sample_cursor < loss_cursor + 4800 && Instant::now() < deadline {
            thread::yield_now();
        }
        let captured_at_loss = session.captured_frames();
        let drained_cursor = session.status().sample_cursor;
        while session.status().sample_cursor < drained_cursor + 960 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(session.captured_frames(), captured_at_loss);
        assert!(captured_at_loss >= captured_before_disconnect);
        assert!(session.claim_source_loss_event().is_some());
        assert_eq!(session.claim_source_loss_event(), None);

        drop(session);
        let _captured_bytes = reader.join().unwrap();
    }

    #[test]
    fn meter_reports_no_frames_separately_from_unavailable() {
        let (_sender, receiver) = mpsc::channel();
        let source = NativeAudioSource {
            device_id: 42,
            device_name: "Built-in Microphone".to_string(),
            receiver: Some(receiver),
            stats: Arc::new(AudioCaptureStats::default()),
            processing_settings: AudioProcessingSettingsHandle::new(
                AudioProcessingSettings::default(),
            ),
            stop: Arc::new(AtomicBool::new(false)),
            stop_on_drop: true,
            #[cfg(debug_assertions)]
            caption_contract_test_injector: None,
            #[cfg(debug_assertions)]
            caption_contract_test_producer: None,
            #[cfg(target_os = "macos")]
            audio_unit: None,
        };

        let result = sample_meter_from_source(source, Duration::from_millis(1));

        assert_eq!(result.status, AudioMeterStatus::NoFrames);
        assert!(
            result
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("did not send audio frames")
        );
    }

    #[test]
    fn fake_pcm_frames_keep_monotonic_timestamps() {
        let frames = fake_pcm_frames(4_800, 480, 440.0);
        assert!(frames.len() > 1);
        assert_eq!(frames[0].timestamp_micros, 0);
        assert_eq!(frames[0].sample_rate, NATIVE_AUDIO_SAMPLE_RATE);
        assert_eq!(frames[0].channels, NATIVE_AUDIO_CHANNELS);

        for pair in frames.windows(2) {
            assert!(pair[1].timestamp_micros > pair[0].timestamp_micros);
        }
    }

    // Plan 021 F3: session_peak is the max over the recording window (the
    // live meter only keeps the LAST frame's peak, which reads 0 the moment
    // the speaker pauses), and it resets with the window so a silent second
    // take is not masked by a loud first one.
    #[test]
    fn session_peak_holds_the_window_maximum_and_resets() {
        let stats = AudioCaptureStats::default();
        assert_eq!(stats.session_peak(), 0.0);

        stats.record_live_peak(0.25);
        stats.record_live_peak(0.9);
        stats.record_live_peak(0.1);
        // Live meter follows the last frame; the session keeps the loudest.
        assert!((stats.live_peak() - 0.1).abs() < 1e-3);
        assert!((stats.session_peak() - 0.9).abs() < 1e-3);

        stats.reset_recording_window();
        assert_eq!(stats.session_peak(), 0.0);
    }

    #[test]
    fn raw_capture_health_is_independent_of_processed_peak_and_resets() {
        let stats = AudioCaptureStats::default();
        stats.record_capture_evidence(480, 0.004);
        stats.record_live_peak(0.0);
        assert_eq!(stats.received_capture_frames(), 480);
        assert_eq!(stats.capture_session_peak(), 0.004);
        assert_eq!(stats.session_peak(), 0.0);
        stats.reset_recording_window();
        assert_eq!(stats.received_capture_frames(), 0);
        assert_eq!(stats.capture_session_peak(), 0.0);
        stats.record_capture_evidence(480, 0.0);
        stats.record_live_peak(0.9);
        assert_eq!(stats.capture_session_peak(), 0.0);
    }

    #[test]
    fn queued_audio_frames_are_discarded_before_fifo_writer_starts() {
        let (sender, receiver) = mpsc::sync_channel(AUDIO_RING_CAPACITY_PACKETS);
        for frame in fake_pcm_frames(1_920, 480, 440.0) {
            sender.try_send(frame).unwrap();
        }

        assert_eq!(discard_preroll_audio_frames(&receiver), 1_920);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn recording_audio_stats_start_after_preroll() {
        let stats = AudioCaptureStats::default();
        stats.captured_frames.fetch_add(48_000, Ordering::Relaxed);
        stats.dropped_frames.fetch_add(4_800, Ordering::Relaxed);
        stats.fifo_write_errors.fetch_add(1, Ordering::Relaxed);

        stats.reset_recording_window();

        assert_eq!(stats.captured_frames(), 0);
        assert_eq!(stats.dropped_frames(), 0);
        assert_eq!(stats.fifo_write_errors.load(Ordering::Relaxed), 0);

        stats.record_captured_frames(480);
        stats.record_dropped_frames(96);

        assert_eq!(stats.captured_frames(), 480);
        assert_eq!(stats.dropped_frames(), 96);

        stats.finish_recording_window();
        stats.record_captured_frames(480);
        stats.record_dropped_frames(96);

        assert_eq!(stats.captured_frames(), 480);
        assert_eq!(stats.dropped_frames(), 96);

        stats.reset_recording_window();
        stats.record_captured_frames(240);

        assert_eq!(stats.captured_frames(), 240);
        assert_eq!(stats.dropped_frames(), 0);
    }

    #[test]
    fn native_audio_recording_window_reset_cannot_revive_an_intentionally_stopped_input() {
        let stats = AudioCaptureStats::default();
        stats.reset_recording_window();
        stats.mark_live();
        stats.mark_stopped();

        // Models the FIFO writer's second counter reset winning the scheduler
        // immediately after the caller has requested an intentional stop.
        stats.reset_recording_window();

        assert_eq!(stats.input_state(), NativeAudioInputState::Stopped);
        assert_eq!(stats.claim_source_loss_event(), None);
    }

    #[test]
    fn recording_audio_coverage_uses_the_counter_window_and_freezes_at_stop() {
        let stats = AudioCaptureStats::default();
        let sampler_started_at = Instant::now();
        let counter_window_started_at = sampler_started_at + Duration::from_millis(500);
        stats.reset_recording_window_at(counter_window_started_at);
        stats.record_captured_frames(9 * u64::from(NATIVE_AUDIO_SAMPLE_RATE));

        let stopped_at = counter_window_started_at + Duration::from_secs(9);
        stats.finish_recording_window_at(stopped_at);
        let sampled_after_finalization = stopped_at + Duration::from_millis(700);
        let capture_elapsed = stats
            .recording_window_elapsed_at(sampled_after_finalization)
            .expect("recording counter window is available");

        assert_eq!(capture_elapsed, Duration::from_secs(9));
        let aligned_coverage = audio_capture_coverage(
            stats.captured_frames(),
            capture_elapsed.as_secs_f64(),
            NATIVE_AUDIO_SAMPLE_RATE,
        )
        .unwrap();
        assert!((aligned_coverage - 1.0).abs() < f64::EPSILON);

        // The old sampler-task clock included both the delayed counter reset and FFmpeg
        // finalization. The same gap-free capture therefore failed the honest 95% gate.
        let old_sampler_elapsed = sampled_after_finalization.duration_since(sampler_started_at);
        let old_coverage = audio_capture_coverage(
            stats.captured_frames(),
            old_sampler_elapsed.as_secs_f64(),
            NATIVE_AUDIO_SAMPLE_RATE,
        )
        .unwrap();
        assert!(old_coverage < 0.95, "old coverage was {old_coverage}");
    }

    #[test]
    fn gain_and_mute_are_deterministic() {
        let input = [0.25, 0.25, 0.5, 0.5];
        let gained = process_interleaved_f32(
            &input,
            2,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 6.0,
                muted: false,
            },
        );
        assert!(gained[0] > input[0]);
        assert!(gained[1] > input[1]);

        let muted = process_interleaved_f32(
            &input,
            2,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 24.0,
                muted: true,
            },
        );
        assert!(muted.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn shared_native_capture_frame_applies_controls_before_caption_fanout() {
        let muted = processed_capture_frame(
            &[0.8, 0.8, -0.5, -0.5],
            2,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 24.0,
                muted: true,
            },
            &mut VoiceFold::default(),
            42,
        );
        assert_eq!(muted.timestamp_micros, 42);
        assert!(muted.samples.iter().all(|sample| *sample == 0.0));

        let gained = processed_capture_frame(
            &[0.1, 0.1],
            2,
            AudioProcessingSettings {
                noise_suppression: Default::default(),
                gain_db: 6.0,
                muted: false,
            },
            &mut VoiceFold::default(),
            43,
        );
        assert!(gained.samples[0] > 0.1);
        assert_eq!(gained.samples[0], gained.samples[1]);
    }

    #[test]
    fn room_microphone_fixture_hz_is_an_audible_tone_or_nothing() {
        assert_eq!(parse_room_microphone_fixture_hz("440"), Some(440.0));
        assert_eq!(parse_room_microphone_fixture_hz(" 1100.5 "), Some(1100.5));
        for refused in ["", "0", "-440", "19", "20001", "NaN", "inf", "440hz"] {
            assert_eq!(parse_room_microphone_fixture_hz(refused), None, "{refused}");
        }
    }

    #[test]
    fn room_microphone_fixture_is_the_smokes_host_tone_bursts() {
        let rate = u64::from(NATIVE_AUDIO_SAMPLE_RATE);
        // 250 ms of 0.5 sin(2 pi f t), then 250 ms of silence, every 500 ms.
        for frame in [
            0,
            1,
            100,
            rate / 4 - 1,
            rate / 2,
            rate / 2 + 7,
            10 * rate + 3,
        ] {
            let seconds = frame as f64 / rate as f64;
            let want = 0.5 * (std::f64::consts::TAU * 440.0 * seconds).sin();
            let got = f64::from(room_microphone_fixture_sample(frame, 440.0));
            assert!((got - want).abs() < 1e-5, "frame {frame}: {got} vs {want}");
        }
        for frame in [rate / 4, rate / 4 + 1, rate / 2 - 1, rate + rate / 4 + 9] {
            assert_eq!(room_microphone_fixture_sample(frame, 440.0), 0.0, "{frame}");
        }
        // The bursts carry the tone at its level: a quarter second's peak is
        // close to 0.5, never over.
        let peak = (0..rate / 4)
            .map(|frame| room_microphone_fixture_sample(frame, 440.0).abs())
            .fold(0.0f32, f32::max);
        assert!((0.49..=0.5).contains(&peak), "{peak}");
    }

    #[test]
    fn caption_contract_test_source_delivers_permissionless_warmup_frames() {
        let mut source = start_caption_contract_test_audio_source(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 6.0,
            muted: true,
        })
        .expect("debug caption source should start without a device");
        let stats = source.stats_handle();
        let receiver = source
            .receiver
            .take()
            .expect("debug caption source owns its receiver");
        let frame = receiver
            .recv_timeout(Duration::from_millis(500))
            .expect("debug caption source should deliver a warmup frame");

        assert_eq!(frame.frame_count(), 960);
        assert!(frame.samples.iter().all(|sample| *sample == 0.0));
        assert!(stats.captured_frames() >= 960);
    }

    /// 10 ms of sound that ends at `end`.
    fn sound_until(end: Instant) -> AudioFrame {
        AudioFrame {
            timestamp_micros: 0,
            captured_within: None,
            captured_at: end,
            sample_rate: 48_000,
            channels: 2,
            samples: vec![0.5; 960],
        }
    }

    fn mute_handle(on: Option<Option<Instant>>, past: &[(Instant, Instant)]) -> MuteTimes {
        let past = past.iter().map(|(from, to)| (Some(*from), *to)).collect();
        MuteTimes { past, on }
    }

    fn silent_frames(times: MuteTimes, end: Instant) -> std::ops::Range<usize> {
        let handle = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        *handle.mutes.lock().unwrap() = times;
        let mut frame = sound_until(end);
        handle.silence_muted(&mut frame);
        let silent = |frame: &[f32]| frame == [0.0, 0.0];
        assert!(
            frame
                .samples
                .chunks_exact(2)
                .all(|frame| silent(frame) || frame == [0.5, 0.5])
        );
        let frames: Vec<bool> = frame.samples.chunks_exact(2).map(silent).collect();
        let first = frames.iter().position(|silent| *silent).unwrap_or(0);
        let count = frames.iter().filter(|silent| **silent).count();
        assert!(frames[first..first + count].iter().all(|silent| *silent));
        first..first + count
    }

    #[test]
    fn a_buffer_is_silent_where_it_was_captured_muted() {
        let end = Instant::now() + Duration::from_secs(1);
        let ago = |micros| end - Duration::from_micros(micros);
        // Never muted: nothing changes.
        assert_eq!(silent_frames(mute_handle(None, &[]), end), 0..0);
        // On from the beginning, from its middle, and from after its end.
        assert_eq!(silent_frames(mute_handle(Some(None), &[]), end), 0..480);
        let on = |at| mute_handle(Some(Some(at)), &[]);
        assert_eq!(silent_frames(on(ago(5_000)), end), 240..480);
        assert_eq!(silent_frames(on(end), end), 0..0);
        // Over: before it, in it, around it. A sample partly muted is muted.
        let past = |from, to| mute_handle(None, &[(ago(from), ago(to))]);
        assert_eq!(silent_frames(past(20_000, 10_000), end), 0..0);
        assert_eq!(silent_frames(past(7_500, 2_500), end), 120..360);
        assert_eq!(silent_frames(past(7_490, 2_510), end), 120..360);
        assert_eq!(silent_frames(past(50_000, 0), end), 0..480);
        // Two that follow each other.
        let two = [(ago(9_000), ago(5_000)), (ago(5_000), ago(1_000))];
        assert_eq!(silent_frames(mute_handle(None, &two), end), 48..432);
    }

    /// Sound without capture times is silent as a whole when a mute touches the
    /// span it can come from, and only then.
    #[test]
    fn a_piece_is_silent_when_a_mute_touches_its_span() {
        let end = Instant::now() + Duration::from_secs(1);
        let ago = |ms| end - Duration::from_millis(ms);
        let silent = |times: MuteTimes| {
            let handle = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
            *handle.mutes.lock().unwrap() = times;
            let mut frame = sound_until(ago(100));
            frame.captured_within = Some((ago(400), end));
            let silenced = handle.silence_muted(&mut frame);
            assert!(
                frame
                    .samples
                    .iter()
                    .all(|sample| (*sample == 0.0) == silenced)
            );
            silenced
        };
        let past = |from, to| mute_handle(None, &[(ago(from), ago(to))]);
        assert!(!silent(mute_handle(None, &[])));
        assert!(!silent(past(500, 400)), "over when the span begins");
        assert!(silent(past(500, 399)), "one ms into the span");
        assert!(silent(past(300, 290)), "within it");
        assert!(silent(past(500, 0)), "around it");
        assert!(silent(mute_handle(Some(Some(ago(1))), &[])), "still on");
        assert!(!silent(mute_handle(Some(Some(end)), &[])), "after it");
        assert!(silent(mute_handle(Some(None), &[])), "on from the start");
    }

    #[test]
    fn a_mute_is_remembered_with_its_release_until_no_buffer_can_wait_for_it() {
        let start = Instant::now() + Duration::from_secs(1);
        let at = |ms| start + Duration::from_millis(ms);
        let mut times = MuteTimes::default();
        times.set(true, at(0));
        // Another control changes: the mute goes on from where it began.
        times.set(true, at(100));
        let whole: Vec<_> = times.within(at(0), at(200)).collect();
        assert_eq!(whole, [(at(0), at(200))]);
        times.set(false, at(300));
        times.set(false, at(310));
        let over: Vec<_> = times.within(at(0), at(1_000)).collect();
        assert_eq!(over, [(at(0), at(300) + MUTE_RELEASE)]);
        // One in the release goes on, a later one is its own.
        times.set(true, at(320));
        times.set(false, at(330));
        times.set(true, at(400));
        times.set(false, at(410));
        let both: Vec<_> = times.within(at(0), at(1_000)).collect();
        let released = |ms| at(ms) + MUTE_RELEASE;
        assert_eq!(both, [(at(0), released(330)), (at(400), released(410))]);
        times.set(false, at(500) + MUTE_MEMORY);
        assert_eq!(times.past.len(), 0);
        let handle = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        *handle.mutes.lock().unwrap() = mute_handle(Some(Some(at(50))), &[]);
        assert!(!handle.muted_within(at(0), at(50)));
        assert!(handle.muted_within(at(0), at(51)));
    }

    #[test]
    fn live_audio_processing_updates_reach_fifo_and_caption_bus_without_restarting_capture() {
        let settings = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        let input = [0.1, 0.1, -0.2, -0.2];

        settings.update(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 6.0,
            muted: false,
        });
        let mut fold = VoiceFold::default();
        let gained = processed_capture_frame_with_handle(&input, 2, &settings, &mut fold, 100);
        let caption_gained = crate::captions::round_trip_caption_audio_test_frame(&gained);
        assert_eq!(caption_gained.samples, gained.samples);
        assert!(gained.samples[0] > input[0]);

        settings.update(AudioProcessingSettings {
            noise_suppression: Default::default(),
            gain_db: 24.0,
            muted: true,
        });
        let muted = processed_capture_frame_with_handle(&input, 2, &settings, &mut fold, 101);
        let caption_muted = crate::captions::round_trip_caption_audio_test_frame(&muted);
        assert!(muted.samples.iter().all(|sample| *sample == 0.0));
        assert!(caption_muted.samples.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn mono_input_is_duplicated_to_stereo() {
        let output = process_interleaved_f32(&[0.1, 0.2], 1, AudioProcessingSettings::default());
        assert_eq!(output, vec![0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn rnnoise_atomic_controls_preserve_mode_gain_and_safety_mute() {
        let handle = AudioProcessingSettingsHandle::new(AudioProcessingSettings::default());
        assert_eq!(
            handle.load().noise_suppression,
            crate::protocol::MicrophoneNoiseSuppression::Off
        );
        handle.update(AudioProcessingSettings {
            gain_db: 6.25,
            muted: true,
            noise_suppression: crate::protocol::MicrophoneNoiseSuppression::Rnnoise,
        });
        let settings = handle.load();
        assert_eq!(
            settings.noise_suppression,
            crate::protocol::MicrophoneNoiseSuppression::Rnnoise
        );
        assert_eq!(settings.gain_db, 6.25);
        assert!(settings.muted);
        handle.update(AudioProcessingSettings::default());
        assert_eq!(
            handle.load().noise_suppression,
            crate::protocol::MicrophoneNoiseSuppression::Off
        );
    }

    #[test]
    fn left_only_stereo_input_is_centered() {
        let output = process_interleaved_f32(
            &[0.5, 0.0, -0.25, 0.0],
            2,
            AudioProcessingSettings::default(),
        );
        assert_eq!(output, vec![0.5, 0.5, -0.25, -0.25]);
    }

    #[test]
    fn right_only_stereo_input_is_centered() {
        let output = process_interleaved_f32(
            &[0.0, 0.5, 0.0, -0.25],
            2,
            AudioProcessingSettings::default(),
        );
        assert_eq!(output, vec![0.5, 0.5, -0.25, -0.25]);
    }

    #[test]
    fn true_stereo_input_is_averaged_then_centered() {
        let output = process_interleaved_f32(
            &[0.5, 0.25, -0.25, -0.75],
            2,
            AudioProcessingSettings::default(),
        );
        assert_eq!(output, vec![0.375, 0.375, -0.5, -0.5]);
    }

    #[test]
    fn native_voice_centering_uses_first_two_channels() {
        let output =
            process_interleaved_f32(&[0.6, 0.2, 1.0], 3, AudioProcessingSettings::default());
        assert_eq!(output, vec![0.4, 0.4]);
    }

    // ---- Plan 200 A1: the fold decides per block ---------------------------

    /// Folds `left`/`right` through one persistent [`VoiceFold`] in blocks of
    /// `block` frames, as a live stream does, and returns the mono output.
    fn fold_stream(left: &[f32], right: &[f32], block: usize) -> Vec<f32> {
        let mut fold = VoiceFold::default();
        let interleaved = left
            .iter()
            .zip(right)
            .flat_map(|(left, right)| [*left, *right])
            .collect::<Vec<_>>();
        let mut mono = Vec::with_capacity(left.len());
        for chunk in interleaved.chunks(block * 2) {
            let plan = fold.plan(chunk, 2);
            let output =
                fold_interleaved_f32(chunk, 2, AudioProcessingSettings::default(), plan, true);
            for frame in output.chunks_exact(2) {
                assert_eq!(frame[0], frame[1], "the fold is centered");
                mono.push(frame[0]);
            }
        }
        mono
    }

    /// A sine with its phase computed in f64, so steps compare exactly
    /// across a long fixture.
    fn sine(frames: usize, hz: f64, amplitude: f64, phase: f64) -> Vec<f32> {
        (0..frames)
            .map(|index| {
                (amplitude
                    * (std::f64::consts::TAU * hz * index as f64
                        / f64::from(NATIVE_AUDIO_SAMPLE_RATE)
                        + phase)
                        .sin()) as f32
            })
            .collect()
    }

    /// Deterministic Gaussian noise (an LCG through Box-Muller).
    fn gaussian_noise(frames: usize, sigma: f64) -> Vec<f32> {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut uniform = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 11) as f64 + 0.5) / (1_u64 << 53) as f64
        };
        (0..frames)
            .map(|_| {
                let radius = (-2.0 * uniform().ln()).sqrt();
                (sigma * radius * (std::f64::consts::TAU * uniform()).cos()) as f32
            })
            .collect()
    }

    fn rms_db(samples: &[f32]) -> f64 {
        let mean_square = samples
            .iter()
            .map(|sample| f64::from(*sample) * f64::from(*sample))
            .sum::<f64>()
            / samples.len() as f64;
        10.0 * mean_square.log10()
    }

    fn max_step(samples: &[f32]) -> f32 {
        samples
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn interface_noise_on_the_unused_input_never_halves_the_mic() {
        // A two-input interface: the mic on input 1 at -20 dBFS, input 2's
        // noise floor at sigma 1e-5 (-100 dBFS). The old per-sample rule
        // flipped between the full and the half mic on every noise sample.
        let frames = NATIVE_AUDIO_SAMPLE_RATE as usize;
        let mic = sine(frames, 440.0, 0.1, 0.0);
        let noise = gaussian_noise(frames, 1.0e-5);
        let output = fold_stream(&mic, &noise, 512);
        assert!(
            (rms_db(&output) - rms_db(&mic)).abs() < 0.1,
            "output {} dB vs mic {} dB",
            rms_db(&output),
            rms_db(&mic)
        );
        assert_eq!(output, mic, "the louder input alone, sample for sample");
        // Either input: the fold is symmetric.
        assert_eq!(fold_stream(&noise, &mic, 512), mic);
    }

    #[test]
    fn true_stereo_is_averaged_and_never_jumps_at_a_zero_crossing() {
        let frames = NATIVE_AUDIO_SAMPLE_RATE as usize / 2;
        let left = sine(frames, 440.0, 0.5, 0.0);
        let right = sine(frames, 660.0, 0.5, 1.0);
        let output = fold_stream(&left, &right, 480);
        let average = left
            .iter()
            .zip(&right)
            .map(|(left, right)| (left + right) * 0.5)
            .collect::<Vec<_>>();
        assert_eq!(output, average);
        // Each channel crosses zero hundreds of times; the fold never jumps
        // past the average's own slope.
        let bound = 0.5 * (max_step(&left) + max_step(&right)) + 1.0e-6;
        assert!(
            max_step(&output) <= bound,
            "{} > {bound}",
            max_step(&output)
        );
    }

    #[test]
    fn identical_channels_fold_to_themselves_exactly() {
        // The bus folds frames the CoreAudio callback already centered; that
        // second fold must be the identity.
        let frames = 48_000;
        let mut signal = sine(frames, 220.0, 0.3, 0.0);
        signal[10_000..20_000].fill(0.0);
        for (sample, noise) in signal.iter_mut().zip(gaussian_noise(frames, 1.0e-6)) {
            *sample += noise;
        }
        assert_eq!(fold_stream(&signal, &signal, 480), signal);
    }

    #[test]
    fn exact_silence_stays_exact_silence() {
        let silence = vec![0.0; 48_000];
        let output = fold_stream(&silence, &silence, 512);
        assert!(output.iter().all(|sample| sample.to_bits() == 0));
        let mut fold = VoiceFold::default();
        fold.plan(&[0.0; 960], 2);
        assert_eq!(fold.mode, FoldMode::Average, "silence never gates");
    }

    #[test]
    fn a_mode_switch_crossfades_without_a_click() {
        // Mono on both inputs for 0.5 s (averaged), then input 2 goes quiet.
        // The detector moves to input 1 alone once input 2 is 20 dB down,
        // crossfading the weights across one block.
        let frames = 2 * NATIVE_AUDIO_SAMPLE_RATE as usize;
        let left = sine(frames, 440.0, 0.25, 0.0);
        let mut right = left.clone();
        let cut = frames / 4;
        right[cut..].fill(0.0);
        let output = fold_stream(&left, &right, 480);
        // The steady state after the switch is input 1 alone; the region
        // checked starts after the input's own cut and spans the switch.
        let steady = max_step(&output[frames - frames / 4..]);
        let switching = &output[cut + 480..];
        assert!(
            max_step(switching) <= steady * 1.01,
            "switch step {} vs steady {steady}",
            max_step(switching)
        );
        assert_eq!(
            output[frames - 480..],
            left[frames - 480..],
            "the switch happened: input 1 alone"
        );
        // Before the detector switches, the quiet input still averages in.
        assert_eq!(output[cut + 480], left[cut + 480] * 0.5);
    }

    #[test]
    fn fold_mode_has_hysteresis_and_a_silence_floor() {
        let level = |db: f64| 10.0_f64.powf(db / 10.0);
        let at = |left: f64, right: f64| [level(left), level(right)];
        assert_eq!(FoldMode::Average.next(at(-20.0, -35.0)), FoldMode::Average);
        assert_eq!(FoldMode::Average.next(at(-20.0, -41.0)), FoldMode::Left);
        assert_eq!(FoldMode::Average.next(at(-41.0, -20.0)), FoldMode::Right);
        // Inside the 12-20 dB band a single-channel fold holds...
        assert_eq!(FoldMode::Left.next(at(-20.0, -35.0)), FoldMode::Left);
        assert_eq!(FoldMode::Right.next(at(-35.0, -20.0)), FoldMode::Right);
        // ...and returns to averaging under 12 dB.
        assert_eq!(FoldMode::Left.next(at(-20.0, -31.0)), FoldMode::Average);
        assert_eq!(FoldMode::Right.next(at(-31.0, -20.0)), FoldMode::Average);
        // A swap goes straight to the other channel.
        assert_eq!(FoldMode::Left.next(at(-45.0, -20.0)), FoldMode::Right);
        // Both under -110 dBFS: averaged, whatever the gap.
        assert_eq!(FoldMode::Left.next(at(-115.0, -200.0)), FoldMode::Average);
        assert_eq!(FoldMode::Average.next([0.0, 0.0]), FoldMode::Average);
        assert_eq!(FoldMode::Average.next(at(-105.0, -200.0)), FoldMode::Left);
    }

    #[test]
    fn a_new_stream_decides_from_its_first_block_and_a_bad_block_changes_nothing() {
        let mut fold = VoiceFold::default();
        let plan = fold.plan(&[0.5, 0.0, -0.5, 0.0], 2);
        assert_eq!(plan.from, FoldMode::Left, "no fade in from a default");
        assert_eq!(plan.to, FoldMode::Left);
        let plan = fold.plan(&[f32::NAN, 0.5, 0.25, 0.5], 2);
        assert_eq!((plan.from, plan.to), (FoldMode::Left, FoldMode::Left));
        assert!(fold.energy.unwrap().iter().all(|energy| energy.is_finite()));
        // Mono input has nothing to fold.
        assert_eq!(
            process_interleaved_f32(&[0.1, 0.2], 1, AudioProcessingSettings::default()),
            vec![0.1, 0.1, 0.2, 0.2]
        );
    }

    #[test]
    fn a_microphone_off_48_khz_gets_a_plain_warning() {
        assert_eq!(
            microphone_sample_rate_warning("Shure MV7", 44_100.0).as_deref(),
            Some(
                "Shure MV7 runs at 44.1 kHz. Set it to 48 kHz in Audio MIDI Setup for the best recording."
            )
        );
        assert_eq!(
            microphone_sample_rate_warning("Scarlett 2i2 USB", 96_000.0).as_deref(),
            Some(
                "Scarlett 2i2 USB runs at 96 kHz. Set it to 48 kHz in Audio MIDI Setup for the best recording."
            )
        );
        assert!(
            microphone_sample_rate_warning("Old mic", 22_050.0)
                .unwrap()
                .contains("runs at 22.05 kHz.")
        );
        assert!(
            microphone_sample_rate_warning("Interface", 88_200.0)
                .unwrap()
                .contains("runs at 88.2 kHz.")
        );
        for fine in [48_000.0, 48_000.2, 47_999.8] {
            assert_eq!(microphone_sample_rate_warning("Mic", fine), None, "{fine}");
        }
        for unreadable in [0.0, -44_100.0, f64::NAN, f64::INFINITY] {
            assert_eq!(microphone_sample_rate_warning("Mic", unreadable), None);
        }
        // Never read as a permission problem (`permission_or_unavailable`).
        let warning = microphone_sample_rate_warning("Mic", 44_100.0).unwrap();
        assert_eq!(
            permission_or_unavailable(&warning),
            AudioMeterStatus::Unavailable
        );
    }

    #[test]
    fn a_refused_client_format_keeps_the_underlying_error() {
        let warning = microphone_sample_rate_warning("Shure MV7", 44_100.0).unwrap();
        let refused = stream_format_failure_message(
            "Shure MV7",
            Some(&warning),
            "kAudioUnitErr_FormatNotSupported",
        );
        assert_eq!(
            refused,
            format!("{warning} (kAudioUnitErr_FormatNotSupported)")
        );
        // A permission cause under a rate warning still reads as permission.
        let denied = stream_format_failure_message(
            "Shure MV7",
            Some(&warning),
            "Microphone permission denied",
        );
        assert!(denied.starts_with(&warning));
        assert_eq!(
            permission_or_unavailable(&denied),
            AudioMeterStatus::PermissionRequired
        );
        // At 48 kHz there is no warning: the plain failure and its cause.
        assert_eq!(
            stream_format_failure_message("Mic", None, "busy"),
            "Could not set CoreAudio stream format for Mic: busy"
        );
    }

    #[test]
    fn capture_stats_carry_the_device_rate_once_read() {
        let stats = AudioCaptureStats::default();
        assert_eq!(stats.device_sample_rate(), None);
        stats.record_device_sample_rate(44_100.0);
        assert_eq!(stats.device_sample_rate(), Some(44_100.0));
        stats.record_device_sample_rate(f64::NAN);
        assert_eq!(stats.device_sample_rate(), None);
    }

    #[test]
    fn parses_coreaudio_microphone_ids() {
        assert_eq!(
            parse_coreaudio_microphone_id("microphone:coreaudio:42"),
            Some(42)
        );
        assert_eq!(
            parse_coreaudio_microphone_id("microphone:avfoundation:1"),
            None
        );
    }

    #[test]
    fn parses_windows_dshow_microphone_ids() {
        assert_eq!(
            parse_windows_dshow_microphone_id(
                "microphone:windows-dshow:4d6963726f70686f6e65204172726179"
            )
            .as_deref(),
            Some("Microphone Array")
        );
        assert_eq!(
            parse_windows_dshow_microphone_id(&windows_dshow_microphone_device_id(
                r"@\\?\swdevice#mmdevapi#{0.0.1.00000000}"
            ))
            .as_deref(),
            Some(r"@\\?\swdevice#mmdevapi#{0.0.1.00000000}")
        );
        assert_eq!(
            parse_windows_dshow_microphone_id("microphone:windows-dshow:not-hex"),
            None
        );
        assert_eq!(
            parse_windows_dshow_microphone_id("microphone:coreaudio:42"),
            None
        );
    }

    #[test]
    fn describes_windows_mediafoundation_microphone_detail() {
        // Detail may still mention a symbolic link for support triage; the
        // dshow capture name (device id payload) is the friendly name.
        assert_eq!(
            windows_media_foundation_microphone_detail(
                "Microphone Array",
                r"@\\?\swdevice#mmdevapi#{0.0.1.00000000}"
            ),
            r"Windows MediaFoundation microphone `Microphone Array`. Recording uses dshow device `@\\?\swdevice#mmdevapi#{0.0.1.00000000}`."
        );
        assert_eq!(
            windows_media_foundation_microphone_detail("Microphone Array", "Microphone Array"),
            "Windows MediaFoundation microphone. Recording uses dshow device `Microphone Array`."
        );
        // Round-trip the id with the friendly name FFmpeg dshow accepts.
        assert_eq!(
            parse_windows_dshow_microphone_id(&windows_dshow_microphone_device_id(
                "Microphone (HD Pro Webcam C920)"
            ))
            .as_deref(),
            Some("Microphone (HD Pro Webcam C920)")
        );
    }

    #[test]
    fn trims_utf16_null_terminated_microphone_names() {
        let mut value = [0u16; 8];
        value[0] = 'M' as u16;
        value[1] = 'i' as u16;
        value[2] = 'c' as u16;

        assert_eq!(utf16_z(&value).as_deref(), Some("Mic"));
        assert_eq!(utf16_z(&[0, 0, 0]), None);
    }

    #[test]
    fn coreaudio_input_hal_latency_converts_frames() {
        assert_eq!(
            coreaudio_input_hal_latency_duration(0, 0, 0, 48_000.0),
            Duration::ZERO
        );
        // 144 + 48 + 48 = 240 frames at 48 kHz = 5.0 ms.
        assert_eq!(
            coreaudio_input_hal_latency_duration(144, 48, 48, 48_000.0),
            Duration::from_millis(5)
        );
        // 441 frames at 44.1 kHz = 10.0 ms.
        assert_eq!(
            coreaudio_input_hal_latency_duration(300, 100, 41, 44_100.0),
            Duration::from_millis(10)
        );
        // The log gets what a driver reports, past the bound too, and
        // nonsense converts without overflow.
        assert_eq!(
            coreaudio_input_hal_latency_duration(14_400, 0, 0, 48_000.0),
            Duration::from_millis(300)
        );
        assert!(
            coreaudio_input_hal_latency_duration(u32::MAX, u32::MAX, u32::MAX, 48_000.0)
                > MAX_COREAUDIO_INPUT_HAL_LATENCY
        );
        // Invalid sample rates fail safe to zero.
        for bad_rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY, 1e-300] {
            assert_eq!(
                coreaudio_input_hal_latency_duration(240, 48, 48, bad_rate),
                Duration::ZERO
            );
        }
    }

    #[test]
    fn compensate_capture_instant_backs_out_hal_latency_and_clamps() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        // A microphone that reports less than the bound is stamped back by
        // exactly what it reports.
        for reported in (0..=250).map(Duration::from_millis) {
            let compensated = compensate_capture_instant(callback_at, reported);
            assert_eq!(callback_at.duration_since(compensated), reported);
        }
        let clamped = compensate_capture_instant(callback_at, Duration::from_secs(5));
        assert_eq!(
            callback_at.duration_since(clamped),
            MAX_COREAUDIO_INPUT_HAL_LATENCY
        );
    }

    #[test]
    fn processed_capture_frame_at_preserves_compensated_instant() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        let expected = compensate_capture_instant(callback_at, Duration::from_millis(8));
        let mut fold = VoiceFold::default();
        let frame = processed_capture_frame_at(
            &[0.1_f32; 16],
            2,
            AudioProcessingSettings::default(),
            &mut fold,
            1_000,
            expected,
        );
        assert_eq!(frame.captured_at, expected);
    }
}

//! Issue 1064, part 2: what Windows' own audio path (WASAPI) hears from the
//! microphone the recording reads through DirectShow.
//!
//! The silence watchdog (`session_audio::MicrophoneSilenceWatchdog`) calls a
//! microphone silent when its captured peak stays under -80 dBFS for 3 s. On
//! a Logitech C920 that is also what a quiet room sounds like: the camera's
//! own processing holds its idle floor at one or two 16-bit steps, through
//! WASAPI as much as through DirectShow. So a quiet room raised "Your
//! microphone is silent" while the microphone worked. The failure the
//! watchdog exists for is different: DirectShow delivering 1-LSB silence
//! while WASAPI hears the room (#1064). This reference tells the two apart:
//! it reads the same device through WASAPI, shared mode, on its own thread,
//! and keeps a short history of its peaks. The watchdog holds its report only
//! while the reference hears a live but quiet floor. It reports when the
//! reference heard sound the recording did not, when the reference hears
//! exact zeros too (a mute switch, a mute in Windows), and when there is no
//! reference to ask (macOS, Linux, no matching endpoint, a failed start).
// Off Windows nothing builds a reference; the history is the tests' only.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::NATIVE_AUDIO_SAMPLE_RATE;
use crate::session_audio::{CHUNK_FRAMES, MICROPHONE_SILENCE_FLOOR};

/// A window whose loudest reference sample is under this is exact digital
/// zero (-140 dBFS, just under one 24-bit step): the device sends nothing at
/// all, as a mute switch or a mute in Windows does. That is the silence the
/// watchdog is for, so it is never a quiet room. A C920's quiet room stays
/// far above it (about -93 dBFS through WASAPI).
pub(crate) const MICROPHONE_REFERENCE_DIGITAL_ZERO: f32 = 1.0e-7;
/// How much reference history is kept.
const REFERENCE_HISTORY: Duration = Duration::from_secs(10);
/// A reference whose newest slice is older than this has stopped answering.
const REFERENCE_STALE_AFTER: Duration = Duration::from_secs(1);
/// The least reference history inside a window that still answers for it.
/// The reference starts with the microphone, a little after the bus does,
/// so the watchdog's first window is never fully covered.
const REFERENCE_MIN_COVERAGE: Duration = Duration::from_secs(1);
/// WASAPI windows leave this much space at each edge. Slice timestamps
/// lag capture, so the first included slice must clear the previous speech,
/// and the last must precede the end of the chunk being judged.
const REFERENCE_ALIGNMENT_MARGIN: Duration = Duration::from_millis(500);

/// The capture interval used to compare one silent run with WASAPI. Both
/// frame positions are on the bus timeline, where a microphone offset has
/// already shifted their samples. Wall time and playout delay do not move
/// the samples this chunk contains.
pub(crate) fn microphone_reference_window(
    epoch: Instant,
    run_start_frame: u64,
    chunk_start_frame: u64,
    microphone_delay_frames: u64,
) -> Option<Range<Instant>> {
    let capture_time = |frame: u64| {
        let captured = frame.saturating_sub(microphone_delay_frames);
        epoch.checked_add(Duration::from_nanos(
            captured.saturating_mul(1_000_000_000) / u64::from(NATIVE_AUDIO_SAMPLE_RATE),
        ))
    };
    let start = capture_time(run_start_frame)?.checked_add(REFERENCE_ALIGNMENT_MARGIN)?;
    let end = capture_time(chunk_start_frame.checked_add(CHUNK_FRAMES as u64)?)?
        .checked_sub(REFERENCE_ALIGNMENT_MARGIN)?;
    (start < end).then_some(start..end)
}

/// What the reference heard over a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReferenceHearing {
    /// No answer: no reference, a stale one, or too little history.
    Unknown,
    /// The reference heard a live but quiet floor: a quiet room. It hides the
    /// silence report only for a microphone that has already carried real
    /// sound this session (Q229): before that, faint hiss may be a
    /// microphone muted at the source or turned to 0 %.
    Quiet,
    /// The reference heard exact digital zero too: the device sends nothing
    /// (a mute switch, a mute in Windows).
    Zero,
    /// The reference heard sound in the window.
    Sound,
}

/// One slice of actual WASAPI audio. An empty poll contributes no coverage.
#[derive(Debug)]
struct PeakSlice {
    end: Instant,
    covered: Duration,
    peak: f32,
}

/// The reference's recent peaks, oldest first.
#[derive(Debug, Default)]
pub(crate) struct ReferencePeaks {
    slices: VecDeque<PeakSlice>,
}

impl ReferencePeaks {
    fn push(&mut self, end: Instant, covered: Duration, peak: f32) {
        if covered.is_zero() {
            return;
        }
        self.slices.push_back(PeakSlice { end, covered, peak });
        while self
            .slices
            .front()
            .is_some_and(|slice| end.saturating_duration_since(slice.end) > REFERENCE_HISTORY)
        {
            self.slices.pop_front();
        }
    }

    /// What the reference heard in `[end - window, end]`, judged at `now`.
    pub(crate) fn hearing(&self, now: Instant, end: Instant, window: Duration) -> ReferenceHearing {
        let Some(newest) = self.slices.back() else {
            return ReferenceHearing::Unknown;
        };
        if now.saturating_duration_since(newest.end) > REFERENCE_STALE_AFTER || newest.end < end {
            return ReferenceHearing::Unknown;
        }
        let start = end.checked_sub(window).unwrap_or(end);
        let mut covered = Duration::ZERO;
        let mut peak = 0.0_f32;
        for slice in self
            .slices
            .iter()
            .filter(|slice| slice.end > start && slice.end <= end)
        {
            covered += slice
                .covered
                .min(slice.end.saturating_duration_since(start));
            peak = peak.max(slice.peak);
        }
        if covered < REFERENCE_MIN_COVERAGE {
            return ReferenceHearing::Unknown;
        }

        // Any signal the captured path would count as audio must still
        // raise #1064 when only WASAPI heard it.
        if peak >= MICROPHONE_SILENCE_FLOOR {
            ReferenceHearing::Sound
        } else if peak < MICROPHONE_REFERENCE_DIGITAL_ZERO {
            ReferenceHearing::Zero
        } else {
            ReferenceHearing::Quiet
        }
    }
}

/// A WASAPI reading of one microphone, for as long as this lives. Built on
/// Windows only.
pub(crate) struct MicrophoneReference {
    peaks: Arc<Mutex<ReferencePeaks>>,
    stop: Arc<AtomicBool>,
}

impl Drop for MicrophoneReference {
    /// Asks the reader to stop. It is not joined: the bus thread never waits
    /// on a device; the reader sees the flag within one poll and exits.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl MicrophoneReference {
    /// Starts reading the capture endpoint named `device_name` (the
    /// DirectShow name FFmpeg opens). `None` where there is no reference to
    /// take: off Windows, or when the reader thread cannot be spawned. A
    /// device the reader cannot find or open leaves its history empty, which
    /// answers [`ReferenceHearing::Unknown`].
    pub(crate) fn start(device_name: &str) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            let peaks = Arc::new(Mutex::new(ReferencePeaks::default()));
            let stop = Arc::new(AtomicBool::new(false));
            let (thread_peaks, thread_stop) = (peaks.clone(), stop.clone());
            let device_name = device_name.to_string();
            std::thread::Builder::new()
                .name("mic-reference-wasapi".into())
                .spawn(move || windows_reader::run(&device_name, &thread_peaks, &thread_stop))
                .map_err(|error| {
                    tracing::warn!(reason = %error, "Microphone reference reader did not start");
                })
                .ok()?;
            Some(Self { peaks, stop })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = device_name;
            None
        }
    }

    /// What the reference heard in the chunk's capture window. `now` only
    /// checks that the reader still supplies audio.
    pub(crate) fn hearing(&self, now: Instant, window: Range<Instant>) -> ReferenceHearing {
        self.peaks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .hearing(now, window.end, window.end.duration_since(window.start))
    }
}

/// The WASAPI end: one shared-mode capture client on the endpoint whose
/// friendly name is the DirectShow name.
#[cfg(target_os = "windows")]
mod windows_reader {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioCaptureClient,
        IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        STGM_READ,
    };

    use super::ReferencePeaks;

    /// How often the reader drains the client.
    const POLL: Duration = Duration::from_millis(20);
    /// One history slice.
    const SLICE: Duration = Duration::from_millis(100);
    /// The client's buffer: room for several polls.
    const BUFFER_HNS: i64 = 2_000_000;
    const RATE: u32 = 48_000;
    const CHANNELS: u16 = 2;
    /// DirectShow's WaveIn names stop at 31 characters.
    const DSHOW_NAME_LIMIT: usize = 31;
    /// `WAVE_FORMAT_IEEE_FLOAT` (mmreg.h), outside the enabled features.
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

    /// Uninitializes COM on drop when this thread's initialization succeeded.
    struct ComScope(bool);

    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// The reader's whole life. Every failure is logged once and ends it,
    /// which leaves the history empty or stale: the watchdog then judges
    /// alone, as it did before the reference existed.
    pub(super) fn run(
        device_name: &str,
        peaks: &Arc<Mutex<ReferencePeaks>>,
        stop: &Arc<AtomicBool>,
    ) {
        // SAFETY: this thread's own apartment, balanced by `ComScope`.
        let _com = ComScope(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        if let Err(reason) = read(device_name, peaks, stop) {
            tracing::info!(%reason, "Microphone reference ended; the silence watchdog judges alone");
        }
    }

    fn read(
        device_name: &str,
        peaks: &Mutex<ReferencePeaks>,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let device = endpoint(device_name)?;
        // SAFETY: an active endpoint; no activation parameters.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|error| format!("IMMDevice::Activate: {error}"))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(CHANNELS) * 4,
            nBlockAlign: CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: `format` outlives the call; the engine converts the
        // device's mix format to it; no session GUID.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_HNS,
                0,
                &format,
                None,
            )
        }
        .map_err(|error| format!("IAudioClient::Initialize: {error}"))?;
        // SAFETY: an initialized client.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|error| format!("IAudioClient::GetService: {error}"))?;
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        // SAFETY: an initialized client.
        unsafe { client.Start() }.map_err(|error| format!("IAudioClient::Start: {error}"))?;
        tracing::info!("Microphone reference reading \"{device_name}\" through WASAPI");
        let result = drain(&capture, peaks, stop);
        // SAFETY: a started client.
        let _ = unsafe { client.Stop() };
        result
    }

    fn drain(
        capture: &IAudioCaptureClient,
        peaks: &Mutex<ReferencePeaks>,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let mut slice_start = Instant::now();
        let mut slice_peak = 0.0_f32;
        let mut slice_frames = 0_u64;
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(POLL);
            loop {
                // SAFETY: a started capture client.
                let next = unsafe { capture.GetNextPacketSize() }
                    .map_err(|error| format!("GetNextPacketSize: {error}"))?;
                if next == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0_u32;
                let mut flags = 0_u32;
                // SAFETY: out-pointers to locals; the buffer is released below.
                unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
                    .map_err(|error| format!("GetBuffer: {error}"))?;
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 {
                    slice_frames += u64::from(frames);
                } else if !data.is_null() {
                    slice_frames += u64::from(frames);
                    let count = frames as usize * usize::from(CHANNELS);
                    // SAFETY: the engine hands `frames` frames of the f32
                    // stereo format this client was initialized with.
                    let samples = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), count) };
                    for sample in samples {
                        if sample.is_finite() {
                            slice_peak = slice_peak.max(sample.abs());
                        }
                    }
                }
                // SAFETY: releases exactly the buffer just read.
                unsafe { capture.ReleaseBuffer(frames) }
                    .map_err(|error| format!("ReleaseBuffer: {error}"))?;
            }
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(slice_start);
            if elapsed >= SLICE {
                let covered = Duration::from_secs_f64(slice_frames as f64 / f64::from(RATE));
                if !covered.is_zero() {
                    peaks
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(now, covered.min(elapsed), slice_peak);
                }
                slice_start = now;
                slice_peak = 0.0;
                slice_frames = 0;
            }
        }
        Ok(())
    }

    /// The active capture endpoint named `device_name`: the exact name, or,
    /// for a name at DirectShow's 31-character limit, the one endpoint whose
    /// name starts with it.
    fn endpoint(device_name: &str) -> Result<IMMDevice, String> {
        // SAFETY: the enumerator's class, in this thread's apartment.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|error| format!("MMDeviceEnumerator: {error}"))?;
        // SAFETY: a live enumerator.
        let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
            .map_err(|error| format!("EnumAudioEndpoints: {error}"))?;
        // SAFETY: a live collection.
        let count = unsafe { devices.GetCount() }.map_err(|error| format!("GetCount: {error}"))?;
        let mut named = Vec::new();
        for index in 0..count {
            // SAFETY: an index under the count.
            let Ok(device) = (unsafe { devices.Item(index) }) else {
                continue;
            };
            // SAFETY: a live device; read-only store.
            let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
                continue;
            };
            // SAFETY: a live store and a static key.
            let Ok(name) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
                continue;
            };
            named.push((name.to_string(), device));
        }
        let names: Vec<&str> = named.iter().map(|(name, _)| name.as_str()).collect();
        let index = super::matching_endpoint(device_name, &names, DSHOW_NAME_LIMIT)
            .ok_or_else(|| "no capture endpoint has the microphone's name".to_string())?;
        Ok(named.swap_remove(index).1)
    }
}

/// Finds the unique endpoint that matches the DirectShow name, which
/// WaveIn can truncate to its UTF-16 length limit.
fn matching_endpoint(device_name: &str, endpoints: &[&str], dshow_limit: usize) -> Option<usize> {
    let may_be_truncated = device_name.encode_utf16().count() == dshow_limit;
    let mut candidates = endpoints.iter().enumerate().filter(|(_, name)| {
        **name == device_name || (may_be_truncated && name.starts_with(device_name))
    });
    match (candidates.next(), candidates.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A history of `peaks`, one 100 ms slice each, the first starting at `t0`.
    fn history(t0: Instant, peaks: &[f32]) -> ReferencePeaks {
        let mut history = ReferencePeaks::default();
        for (n, peak) in peaks.iter().enumerate() {
            let slice = Duration::from_millis(100);
            let end = t0 + Duration::from_millis(100 * (n as u64 + 1));
            history.push(end, slice, *peak);
        }
        history
    }

    #[test]
    fn a_quiet_room_through_wasapi_is_quiet_and_a_word_is_sound() {
        let t0 = Instant::now();
        // 4 s of a C920's idle floor (about -90 dBFS).
        let quiet = history(t0, &[3.0e-5; 40]);
        let end = t0 + Duration::from_secs(4);
        assert_eq!(
            quiet.hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Quiet
        );
        // The same with one spoken slice (-30 dBFS) inside the window.
        let mut peaks = vec![3.0e-5; 40];
        peaks[25] = 0.03;
        let word = history(t0, &peaks);
        assert_eq!(
            word.hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Sound
        );
        // Just under the floor is still quiet; at it is sound.
        peaks[25] = MICROPHONE_SILENCE_FLOOR * 0.99;
        assert_eq!(
            history(t0, &peaks).hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Quiet
        );
        peaks[25] = MICROPHONE_SILENCE_FLOOR;
        assert_eq!(
            history(t0, &peaks).hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Sound
        );
    }

    /// A mute switch, or a mute in Windows, reaches WASAPI as exact zeros:
    /// that is no quiet room, so the watchdog keeps its report.
    #[test]
    fn exact_zero_through_wasapi_is_a_mute_not_a_quiet_room() {
        let t0 = Instant::now();
        let end = t0 + Duration::from_secs(4);
        let window = Duration::from_secs(3);
        assert_eq!(
            history(t0, &[0.0; 40]).hearing(end, end, window),
            ReferenceHearing::Zero
        );
        // One 24-bit step is already a live floor.
        let step = 1.0 / 8_388_608.0;
        assert!(step >= MICROPHONE_REFERENCE_DIGITAL_ZERO);
        assert_eq!(
            history(t0, &[step; 40]).hearing(end, end, window),
            ReferenceHearing::Quiet
        );
    }

    #[test]
    fn a_word_after_the_window_does_not_count() {
        let t0 = Instant::now();
        let mut peaks = vec![3.0e-5; 40];
        // Spoken in the last half second, which the recording has not
        // reached yet.
        peaks[38] = 0.1;
        let history = history(t0, &peaks);
        let now = t0 + Duration::from_secs(4);
        let end = now - REFERENCE_ALIGNMENT_MARGIN;
        assert_eq!(
            history.hearing(now, end, Duration::from_millis(2500)),
            ReferenceHearing::Quiet
        );
        assert_eq!(
            history.hearing(now, now, Duration::from_millis(2500)),
            ReferenceHearing::Sound
        );
    }

    #[test]
    fn the_word_ending_at_the_silent_runs_start_is_outside_the_window() {
        let epoch = Instant::now();
        let rate = u64::from(NATIVE_AUDIO_SAMPLE_RATE);
        let mut peaks = [3.0e-5; 50];
        // The last word ends at 2 s. Receipt timestamps put its final slice
        // at 2.1 s, inside the silent run without an opening margin.
        peaks[20] = 0.1;
        let history = history(epoch, &peaks);
        let now = epoch + Duration::from_secs(5);
        let window =
            microphone_reference_window(epoch, 2 * rate, 5 * rate - CHUNK_FRAMES as u64, 0)
                .unwrap();
        assert_eq!(window.start, epoch + Duration::from_millis(2500));
        assert_eq!(
            history.hearing(now, window.end, window.end.duration_since(window.start)),
            ReferenceHearing::Quiet
        );
        assert_eq!(
            history.hearing(now, window.end, Duration::from_millis(2500)),
            ReferenceHearing::Sound,
            "without the opening margin the previous word would be included"
        );
    }

    #[test]
    fn the_capture_window_excludes_later_speech_when_the_bus_runs_behind() {
        let epoch = Instant::now();
        let rate = u64::from(NATIVE_AUDIO_SAMPLE_RATE);
        let offset = 850 * rate / 1000;
        let mut peaks = [3.0e-5; 67];
        peaks[50] = 0.1; // WASAPI heard a later word at 5.1 s.
        let history = history(epoch, &peaks);
        let now = epoch + Duration::from_millis(6700);
        let window = microphone_reference_window(
            epoch,
            2 * rate + offset,
            5 * rate + offset - CHUNK_FRAMES as u64,
            offset,
        )
        .unwrap();

        assert_eq!(
            window,
            epoch + Duration::from_millis(2500)..epoch + Duration::from_millis(4500)
        );
        assert_eq!(
            history.hearing(now, window.end, window.end.duration_since(window.start)),
            ReferenceHearing::Quiet
        );
        // Backing up from the delayed wall clock instead of the cursor lets
        // the later word leak in, even after both margins.
        let wall_clock_end = now - Duration::from_millis(850 + 120 + 500);
        assert_eq!(
            history.hearing(now, wall_clock_end, Duration::from_secs(2)),
            ReferenceHearing::Sound
        );
    }

    #[test]
    fn no_history_too_little_or_a_stale_reader_is_unknown() {
        let t0 = Instant::now();
        let window = Duration::from_secs(3);
        assert_eq!(
            ReferencePeaks::default().hearing(t0, t0, window),
            ReferenceHearing::Unknown
        );
        // Half a second of history covers too little of the window.
        let short = history(t0, &[3.0e-5; 5]);
        let end = t0 + Duration::from_millis(500);
        assert_eq!(short.hearing(end, end, window), ReferenceHearing::Unknown);
        // A second and a half started late in the window still answers.
        let late = history(t0, &[3.0e-5; 15]);
        let end = t0 + Duration::from_millis(1500);
        assert_eq!(late.hearing(end, end, window), ReferenceHearing::Quiet);
        // A reader that stopped two seconds ago does not answer for now.
        let stopped = history(t0, &[0.5; 20]);
        let now = t0 + Duration::from_secs(4);
        assert_eq!(stopped.hearing(now, now, window), ReferenceHearing::Unknown);
        // Nor for a window that ends after its newest slice.
        let fresh = history(t0, &[0.5; 20]);
        let now = t0 + Duration::from_millis(2100);
        assert_eq!(
            fresh.hearing(now, now + Duration::from_millis(200), window),
            ReferenceHearing::Unknown
        );
    }

    #[test]
    fn a_weak_signal_above_the_capture_floor_is_still_sound() {
        let t0 = Instant::now();
        let end = t0 + Duration::from_secs(3);
        // -70 dBFS carries audio; one 16-bit step is still a quiet floor.
        let mut peaks = [1.0 / 32_768.0; 30];
        peaks[20] = 10_f32.powf(-70.0 / 20.0);
        assert_eq!(
            history(t0, &peaks).hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Sound
        );
    }

    #[test]
    fn empty_polls_and_sparse_packets_do_not_prove_coverage() {
        let t0 = Instant::now();
        let window = Duration::from_secs(3);
        let mut sparse = ReferencePeaks::default();
        for slice in 1..=30 {
            sparse.push(
                t0 + Duration::from_millis(100 * slice),
                Duration::from_millis(20),
                0.0,
            );
        }
        let end = t0 + window;
        assert_eq!(sparse.hearing(end, end, window), ReferenceHearing::Unknown);

        let mut stalled = history(t0, &[3.0e-5; 10]);
        for slice in 11..=30 {
            stalled.push(t0 + Duration::from_millis(100 * slice), Duration::ZERO, 0.0);
        }
        assert_eq!(stalled.hearing(end, end, window), ReferenceHearing::Unknown);
        assert_eq!(stalled.slices.len(), 10);
    }

    #[test]
    fn the_history_keeps_ten_seconds() {
        let t0 = Instant::now();
        let history = history(t0, &[0.5; 300]);
        assert!(history.slices.len() <= 101);
        // The loud start is long gone; the window still sees the recent slices.
        let end = t0 + Duration::from_secs(30);
        assert_eq!(
            history.hearing(end, end, Duration::from_secs(3)),
            ReferenceHearing::Sound
        );
    }

    #[test]
    fn ambiguous_exact_and_truncated_endpoint_names_are_unavailable() {
        let label = "Microphone";
        assert_eq!(matching_endpoint(label, &[label, label], 31), None);

        let truncated = "Headset Microphone (Some Long W";
        assert_eq!(
            matching_endpoint(
                truncated,
                &[truncated, "Headset Microphone (Some Long Wireless)"],
                31
            ),
            None
        );
    }

    #[test]
    fn the_endpoint_is_the_exact_name_or_the_one_a_cut_name_starts() {
        let endpoints = [
            "Microphone (HD Pro Webcam C920)",
            "Microphone Array (Realtek(R) Audio)",
            "Headset Microphone (Some Long Wireless Headset Name)",
        ];
        assert_eq!(
            matching_endpoint("Microphone (HD Pro Webcam C920)", &endpoints, 31),
            Some(0)
        );
        // DirectShow cut this one at 31 characters.
        assert_eq!(
            matching_endpoint("Headset Microphone (Some Long W", &endpoints, 31),
            Some(2)
        );
        // A short name never matches by prefix.
        assert_eq!(matching_endpoint("Microphone", &endpoints, 31), None);
        // Two endpoints starting with a cut name: no guess.
        let twins = [
            "Headset Microphone (Some Long Wireless A)",
            "Headset Microphone (Some Long Wireless B)",
        ];
        assert_eq!(
            matching_endpoint("Headset Microphone (Some Long W", &twins, 31),
            None
        );
        assert_eq!(matching_endpoint("Missing", &endpoints, 31), None);
    }
}

//! Linux system audio capture through PipeWire: one input stream that the
//! session manager links to the default sink's monitor ports.
//!
//! [`SystemAudioCapture`] has the same public API and consumer contract as
//! `system_audio_capture_windows.rs`:
//! - [`SystemAudioCapture::start`] blocks for up to
//!   [`SYSTEM_AUDIO_START_BUDGET`]. Call it from a blocking context, never
//!   directly from an async task.
//! - Every frame is 48 kHz stereo interleaved f32 on a bounded channel.
//!   PipeWire does not date monitor buffers, so `timestamp_micros` is a
//!   continuous sample-clock position and `captured_at` is the `Instant` at
//!   the END of the packet, the convention `SourceClock::new` reads.
//! - Silence is not loss. A suspended sink or an idle desktop may deliver no
//!   packets; this producer has no silence watchdog.
//! - Loss is explicit: [`SystemAudioCapture::failure`] turns `Some` when the
//!   stream errors or disconnects, and the frame channel then disconnects. A
//!   disconnect with no failure means the capture was stopped on purpose.
//! - [`SystemAudioCapture::stop`] and `Drop` are bounded by
//!   [`SYSTEM_AUDIO_STOP_BUDGET`]; they never block forever.
//!
//! PipeWire objects stay on the owner thread. Only the bounded PCM channel,
//! counters and failure slot are shared with the bus. Every libpipewire call
//! on that thread is one of the symbols `linux_pipewire_shim.rs` forwards (or
//! main-loop machinery libwebrtc never stubs), so libwebrtc's inert PipeWire
//! stubs can never be entered.

use std::cell::Cell;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::spa;
use pw::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pw::spa::pod::Pod;
use pw::stream::{StreamFlags, StreamState};

use crate::audio::{AudioCaptureStats, AudioFrame};
use crate::system_audio_capture::{
    BadBufferRun, SYSTEM_AUDIO_CHANNELS, SYSTEM_AUDIO_QUEUE_CAPACITY, SYSTEM_AUDIO_SAMPLE_RATE,
    SYSTEM_AUDIO_START_BUDGET, SYSTEM_AUDIO_STOP_BUDGET, SystemAudioCaptureStats,
    SystemAudioFailure, SystemAudioFailureSlot,
};

const STOP_POLL: Duration = Duration::from_millis(50);
const SAMPLE_BYTES: usize = size_of::<f32>();
const FRAME_BYTES: usize = SYSTEM_AUDIO_CHANNELS as usize * SAMPLE_BYTES;
const FORMAT: AudioFormat = AudioFormat(spa::sys::SPA_AUDIO_FORMAT_F32);
// SPA_CHUNK_FLAG_EMPTY (neutral data) is missing from libspa's ChunkFlags.
const CHUNK_EMPTY: i32 = 1 << 1;

#[derive(Debug, Clone)]
pub(crate) struct SystemAudioCaptureOptions {
    pub(crate) queue_capacity: usize,
}

impl Default for SystemAudioCaptureOptions {
    fn default() -> Self {
        Self {
            queue_capacity: SYSTEM_AUDIO_QUEUE_CAPACITY,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SystemAudioCaptureInfo {
    /// The default sink's monitor receives the complete sink mix.
    pub(crate) pid_excluded: bool,
}

#[derive(Default)]
struct CaptureShared {
    stats: Arc<AudioCaptureStats>,
    rejected_buffers: AtomicU64,
    failure: SystemAudioFailureSlot,
    stopping: AtomicBool,
}

type Startup = mpsc::Sender<Result<SystemAudioCaptureInfo, SystemAudioFailure>>;

pub(crate) struct SystemAudioCapture {
    receiver: Option<mpsc::Receiver<AudioFrame>>,
    shared: Arc<CaptureShared>,
    info: SystemAudioCaptureInfo,
    done: mpsc::Receiver<()>,
    owner: Option<thread::JoinHandle<()>>,
}

impl SystemAudioCapture {
    pub(crate) fn start(options: SystemAudioCaptureOptions) -> Result<Self, SystemAudioFailure> {
        let (sender, receiver) = mpsc::sync_channel(options.queue_capacity.max(1));
        let (startup_tx, startup_rx) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let shared = Arc::new(CaptureShared::default());
        let owner_shared = Arc::clone(&shared);
        let owner = thread::Builder::new()
            .name("system-audio-pipewire".into())
            .spawn(move || {
                if let Err(failure) = run_capture(sender, owner_shared, startup_tx.clone()) {
                    let _ = startup_tx.send(Err(failure));
                }
                let _ = done_tx.send(());
            })
            .map_err(|error| {
                SystemAudioFailure::StartFailed(format!("PipeWire capture thread: {error}"))
            })?;
        match startup_rx.recv_timeout(SYSTEM_AUDIO_START_BUDGET) {
            Ok(Ok(info)) => Ok(Self {
                receiver: Some(receiver),
                shared,
                info,
                done,
                owner: Some(owner),
            }),
            Ok(Err(failure)) => Err(failure),
            Err(error) => {
                // The thread observes cancellation even if it reaches its loop
                // after the caller has given up on startup.
                shared.stopping.store(true, Ordering::Release);
                let detail = match error {
                    mpsc::RecvTimeoutError::Timeout => "PipeWire capture did not start in time",
                    mpsc::RecvTimeoutError::Disconnected => "PipeWire capture thread exited",
                };
                Err(SystemAudioFailure::StartFailed(detail.into()))
            }
        }
    }

    pub(crate) fn take_receiver(&mut self) -> Option<mpsc::Receiver<AudioFrame>> {
        self.receiver.take()
    }

    pub(crate) fn stats_handle(&self) -> Arc<AudioCaptureStats> {
        Arc::clone(&self.shared.stats)
    }

    pub(crate) fn stats(&self) -> SystemAudioCaptureStats {
        SystemAudioCaptureStats {
            captured_frames: self.shared.stats.captured_frames(),
            dropped_frames: self.shared.stats.dropped_frames(),
            rejected_buffers: self.shared.rejected_buffers.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn failure(&self) -> Option<SystemAudioFailure> {
        self.shared.failure.get()
    }

    pub(crate) fn failure_slot(&self) -> SystemAudioFailureSlot {
        self.shared.failure.clone()
    }

    pub(crate) fn info(&self) -> &SystemAudioCaptureInfo {
        &self.info
    }

    pub(crate) fn stop(mut self) -> bool {
        self.shutdown()
    }

    fn shutdown(&mut self) -> bool {
        let Some(owner) = self.owner.take() else {
            return true;
        };
        self.shared.stopping.store(true, Ordering::Release);
        // The owner signals after all PipeWire resources have been released.
        // If teardown stalls, dropping the handle detaches the owner thread.
        match self.done.recv_timeout(SYSTEM_AUDIO_STOP_BUDGET) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => owner.join().is_ok(),
            Err(mpsc::RecvTimeoutError::Timeout) => false,
        }
    }
}

impl Drop for SystemAudioCapture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct StreamLifecycle {
    mainloop: pw::main_loop::MainLoopRc,
    shared: Arc<CaptureShared>,
    startup: Cell<Option<Startup>>,
    started: Cell<bool>,
    connected: Cell<bool>,
    format_ready: Cell<bool>,
}

impl StreamLifecycle {
    fn state_changed(&self, old: StreamState, new: StreamState) {
        self.connected
            .set(matches!(new, StreamState::Paused | StreamState::Streaming));
        match new {
            StreamState::Error(error) => {
                self.fail_stream(format!("PipeWire capture stream: {error}"));
            }
            StreamState::Unconnected if old != StreamState::Unconnected => {
                self.fail_stream("PipeWire capture stream disconnected".into());
            }
            // A negotiated but paused stream can be ready while the sink
            // is idle. Starting doesn't depend on a process callback.
            StreamState::Paused | StreamState::Streaming => self.signal_ready(),
            _ => {}
        }
    }

    fn signal_ready(&self) {
        if self.connected.get()
            && self.format_ready.get()
            && !self.shared.stopping.load(Ordering::Acquire)
            && self.shared.failure.get().is_none()
            && let Some(startup) = self.startup.take()
        {
            self.started.set(true);
            let _ = startup.send(Ok(SystemAudioCaptureInfo {
                pid_excluded: false,
            }));
        }
    }

    fn fail_stream(&self, detail: String) {
        let failure = if self.started.get() {
            SystemAudioFailure::StreamStopped(detail)
        } else {
            SystemAudioFailure::StartFailed(detail)
        };
        self.fail(failure);
    }

    fn fail(&self, failure: SystemAudioFailure) {
        self.connected.set(false);
        self.format_ready.set(false);
        if !self.shared.stopping.load(Ordering::Acquire) {
            self.shared.failure.record(failure);
        }
        self.mainloop.quit();
    }
}

struct CapturePackets {
    sender: mpsc::SyncSender<AudioFrame>,
    next_frame: u64,
    last_end: Option<Instant>,
    resumed: bool,
    bad_buffers: BadBufferRun,
}

impl CapturePackets {
    fn push(&mut self, samples: Vec<f32>, captured_at: Instant, stats: &AudioCaptureStats) {
        let frames = (samples.len() / usize::from(SYSTEM_AUDIO_CHANNELS)) as u64;
        let rate = u64::from(SYSTEM_AUDIO_SAMPLE_RATE);
        if self.resumed {
            if let Some(last_end) = self.last_end {
                let elapsed = captured_at.saturating_duration_since(last_end);
                let elapsed_frames = (elapsed.as_secs_f64() * rate as f64).round() as u64;
                self.next_frame += elapsed_frames.saturating_sub(frames);
            }
            self.resumed = false;
        }
        self.last_end = Some(captured_at);
        let frame = AudioFrame {
            // Sample clock for continuity between packets. The dequeue time
            // estimates the packet's end on the session's monotonic clock.
            timestamp_micros: self.next_frame * 1_000_000 / rate,
            captured_at,
            sample_rate: SYSTEM_AUDIO_SAMPLE_RATE,
            channels: SYSTEM_AUDIO_CHANNELS,
            samples,
        };
        self.next_frame += frames;
        stats.record_captured_frames(frames);
        if let Err(mpsc::TrySendError::Full(_)) = self.sender.try_send(frame) {
            stats.record_dropped_frames(frames);
        }
    }
}

fn packet_samples(
    data: Option<&[u8]>,
    max_size: usize,
    chunk: spa::sys::spa_chunk,
) -> Result<Vec<f32>, &'static str> {
    let size = chunk.size as usize;
    if size == 0 {
        return Ok(Vec::new());
    }
    if size > max_size || !size.is_multiple_of(FRAME_BYTES) {
        return Err("invalid stereo PCM chunk size");
    }
    if chunk.flags & CHUNK_EMPTY != 0 {
        return Ok(vec![0.0; size / SAMPLE_BYTES]);
    }
    if spa::buffer::ChunkFlags::from_bits_retain(chunk.flags)
        .contains(spa::buffer::ChunkFlags::CORRUPTED)
    {
        return Err("corrupt PCM chunk");
    }
    if chunk.stride != 0 && chunk.stride != FRAME_BYTES as i32 {
        return Err("unexpected stereo PCM stride");
    }
    let bytes = data.ok_or("PCM chunk has no mapped data")?;
    if bytes.len() < max_size {
        return Err("PCM mapped data is shorter than its maximum size");
    }
    // Audio ring buffers count offsets through the end. Decode both slices of
    // a chunk that wraps; an already-normalized offset is the common case.
    let offset = chunk.offset as usize % max_size;
    let contiguous = size.min(max_size - offset);
    let first = bytes
        .get(offset..offset + contiguous)
        .ok_or("PCM chunk extends past mapped data")?;
    let second = bytes
        .get(..size - contiguous)
        .ok_or("PCM chunk wraps past mapped data")?;
    let byte_at = |index: usize| {
        if index < contiguous {
            first[index]
        } else {
            second[index - contiguous]
        }
    };
    Ok((0..size)
        .step_by(SAMPLE_BYTES)
        .map(|index| {
            f32::from_ne_bytes([
                byte_at(index),
                byte_at(index + 1),
                byte_at(index + 2),
                byte_at(index + 3),
            ])
        })
        .collect())
}

fn stream_format_pod() -> Result<Vec<u8>, String> {
    let mut audio = AudioInfoRaw::new();
    audio.set_format(FORMAT);
    audio.set_rate(SYSTEM_AUDIO_SAMPLE_RATE);
    audio.set_channels(u32::from(SYSTEM_AUDIO_CHANNELS));
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    audio.set_position(position);
    Ok(spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Format,
            id: spa::sys::SPA_PARAM_EnumFormat,
            properties: audio.into(),
        }),
    )
    .map_err(|error| format!("PipeWire audio format pod: {error:?}"))?
    .0
    .into_inner())
}

fn format_matches(pod: &Pod) -> bool {
    use spa::param::format::{MediaSubtype, MediaType};

    let mut audio = AudioInfoRaw::new();
    matches!(
        spa::param::format_utils::parse_format(pod),
        Ok((MediaType::Audio, MediaSubtype::Raw))
    ) && audio.parse(pod).is_ok()
        && audio.format() == FORMAT
        && audio.rate() == SYSTEM_AUDIO_SAMPLE_RATE
        && audio.channels() == u32::from(SYSTEM_AUDIO_CHANNELS)
}

fn run_capture(
    sender: mpsc::SyncSender<AudioFrame>,
    shared: Arc<CaptureShared>,
    startup: Startup,
) -> Result<(), SystemAudioFailure> {
    let start_failed = SystemAudioFailure::StartFailed;
    let socket = crate::devices::linux_pipewire_socket()
        .ok_or_else(|| start_failed("PipeWire runtime socket is unavailable".into()))?;
    let connection = UnixStream::connect(&socket).map_err(|error| {
        start_failed(format!("PipeWire connect to {}: {error}", socket.display()))
    })?;
    connection
        .set_nonblocking(true)
        .map_err(|error| start_failed(format!("PipeWire socket configuration: {error}")))?;
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|error| start_failed(format!("PipeWire main loop: {error}")))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|error| start_failed(format!("PipeWire context: {error}")))?;
    let core = context
        .connect_fd_rc(connection.into(), None)
        .map_err(|error| start_failed(format!("PipeWire core connection: {error}")))?;

    let lifecycle = Rc::new(StreamLifecycle {
        mainloop: mainloop.clone(),
        shared,
        startup: Cell::new(Some(startup)),
        started: Cell::new(false),
        connected: Cell::new(false),
        format_ready: Cell::new(false),
    });
    // No core listener: `pw_core_add_listener` is not one of the PipeWire
    // symbols the shim forwards. The stream's own Error/Unconnected states
    // carry the capture loss explicitly.
    let stream = pw::stream::StreamBox::new(
        &core,
        "videorc-system-audio",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            *pw::keys::STREAM_CAPTURE_SINK => "true",
            *pw::keys::APP_NAME => "Videorc",
        },
    )
    .map_err(|error| start_failed(format!("PipeWire capture stream: {error}")))?;

    let _stream_listener = stream
        .add_local_listener_with_user_data(CapturePackets {
            sender,
            next_frame: 0,
            last_end: None,
            resumed: false,
            bad_buffers: BadBufferRun::default(),
        })
        .state_changed({
            let lifecycle = Rc::clone(&lifecycle);
            move |_, packets, old, new| {
                if old == StreamState::Streaming && new == StreamState::Paused {
                    // A relink can leave a gap between graph cycles. Keep it
                    // in the sample clock so the next packet lands on time.
                    packets.resumed = true;
                    packets.bad_buffers.good();
                }
                lifecycle.state_changed(old, new);
            }
        })
        .param_changed({
            let lifecycle = Rc::clone(&lifecycle);
            move |_, _, id, param| {
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                lifecycle.format_ready.set(false);
                if let Some(pod) = param {
                    if format_matches(pod) {
                        lifecycle.format_ready.set(true);
                        lifecycle.signal_ready();
                    } else {
                        lifecycle.fail(SystemAudioFailure::UnsupportedFormat(
                            "PipeWire did not negotiate interleaved stereo f32 at 48 kHz".into(),
                        ));
                    }
                }
            }
        })
        .process({
            let lifecycle = Rc::clone(&lifecycle);
            move |stream, packets| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let captured_at = Instant::now();
                if !lifecycle.connected.get()
                    || !lifecycle.format_ready.get()
                    || lifecycle.shared.stopping.load(Ordering::Acquire)
                {
                    return;
                }
                let samples = match buffer.datas_mut() {
                    [data] if !data.as_raw().chunk.is_null() => {
                        let chunk = *data.chunk().as_raw();
                        let max_size = data.as_raw().maxsize as usize;
                        packet_samples(data.data().as_deref(), max_size, chunk)
                    }
                    _ => Err("expected a single interleaved audio plane"),
                };
                match samples {
                    Ok(samples) => {
                        packets.bad_buffers.good();
                        if !samples.is_empty() {
                            packets.push(samples, captured_at, &lifecycle.shared.stats);
                        }
                    }
                    Err(reason) => {
                        lifecycle
                            .shared
                            .rejected_buffers
                            .fetch_add(1, Ordering::Relaxed);
                        if packets.bad_buffers.bad(captured_at) {
                            lifecycle.fail_stream(format!("PipeWire capture buffers: {reason}"));
                        }
                    }
                }
            }
        })
        .register()
        .map_err(|error| start_failed(format!("PipeWire stream listener: {error}")))?;

    let timer = mainloop.loop_().add_timer({
        let lifecycle = Rc::clone(&lifecycle);
        move |_| {
            if lifecycle.shared.stopping.load(Ordering::Acquire) {
                lifecycle.mainloop.quit();
            }
        }
    });
    timer
        .update_timer(Some(STOP_POLL), Some(STOP_POLL))
        .into_result()
        .map_err(|error| start_failed(format!("PipeWire stop timer: {error}")))?;

    let bytes = stream_format_pod().map_err(start_failed)?;
    let pod = Pod::from_bytes(&bytes)
        .ok_or_else(|| start_failed("PipeWire audio format pod is invalid".into()))?;
    stream
        .connect(
            spa::utils::Direction::Input,
            None,
            // The callback copies and enqueues PCM on the main loop.
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut [pod],
        )
        .map_err(|error| start_failed(format!("PipeWire capture stream connect: {error}")))?;
    if !lifecycle.shared.stopping.load(Ordering::Acquire)
        && lifecycle.shared.failure.get().is_none()
    {
        mainloop.run();
        if !lifecycle.shared.stopping.load(Ordering::Acquire)
            && lifecycle.shared.failure.get().is_none()
        {
            lifecycle.fail_stream("PipeWire capture loop exited unexpectedly".into());
        }
    }
    lifecycle.shared.failure.get().map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(offset: u32, size: u32, stride: i32, flags: i32) -> spa::sys::spa_chunk {
        spa::sys::spa_chunk {
            offset,
            size,
            stride,
            flags,
        }
    }

    #[test]
    fn format_offer_is_native_float_stereo_at_48_khz() {
        let bytes = stream_format_pod().unwrap();
        let pod = Pod::from_bytes(&bytes).unwrap();
        assert!(format_matches(pod));
        let mut audio = AudioInfoRaw::new();
        audio.parse(pod).unwrap();
        assert_eq!(
            audio.position()[..2],
            [
                spa::sys::SPA_AUDIO_CHANNEL_FL,
                spa::sys::SPA_AUDIO_CHANNEL_FR
            ]
        );
    }

    #[test]
    fn decodes_stereo_at_the_chunk_offset_without_requiring_alignment() {
        let expected = [0.25_f32, -0.5, -1.0, 0.75];
        let mut bytes = vec![0xff];
        bytes.extend(expected.iter().flat_map(|sample| sample.to_ne_bytes()));
        bytes.push(0xff);
        for stride in [0, 8] {
            let layout = chunk(bytes.len() as u32 + 1, 16, stride, 0);
            assert_eq!(
                packet_samples(Some(&bytes), bytes.len(), layout).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn decodes_a_ring_buffer_chunk_that_wraps_through_the_end() {
        let expected = [0.5_f32, -0.25, 0.75, -1.0];
        let max_size = 24;
        let offset = 20;
        let mut bytes = vec![0xff; max_size];
        for (index, sample) in expected.iter().enumerate() {
            let at = (offset + index * SAMPLE_BYTES) % max_size;
            bytes[at..at + SAMPLE_BYTES].copy_from_slice(&sample.to_ne_bytes());
        }
        assert_eq!(
            packet_samples(Some(&bytes), max_size, chunk(offset as u32, 16, 8, 0)).unwrap(),
            expected
        );
        // The same circular chunk may carry an unwrapped ring-buffer offset.
        assert_eq!(
            packet_samples(
                Some(&bytes),
                max_size,
                chunk((offset + max_size) as u32, 16, 8, 0)
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn silent_and_zero_length_chunks_need_no_readable_data() {
        assert_eq!(
            packet_samples(None, 16, chunk(0, 16, 8, CHUNK_EMPTY)).unwrap(),
            vec![0.0; 4]
        );
        assert!(
            packet_samples(None, 0, chunk(0, 0, 0, 0))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_invalid_sizes_strides_and_missing_or_corrupt_data() {
        let bytes = [0; 16];
        for layout in [
            chunk(0, 24, 8, 0),
            chunk(0, 4, 8, 0),
            chunk(0, 8, 4, 0),
            chunk(0, 8, 8, spa::buffer::ChunkFlags::CORRUPTED.bits()),
        ] {
            assert!(packet_samples(Some(&bytes), bytes.len(), layout).is_err());
        }
        assert!(packet_samples(None, 16, chunk(0, 16, 8, 0)).is_err());
        assert!(packet_samples(Some(&bytes[..8]), 16, chunk(0, 8, 8, 0)).is_err());
    }

    #[test]
    fn full_frame_channel_counts_drops_and_preserves_the_sample_clock() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let stats = AudioCaptureStats::default();
        let mut packets = CapturePackets {
            sender,
            next_frame: 0,
            last_end: None,
            resumed: false,
            bad_buffers: BadBufferRun::default(),
        };
        let now = Instant::now();
        packets.push(vec![0.0; 960], now, &stats);
        packets.push(vec![0.0; 960], now, &stats);
        let first = receiver.try_recv().unwrap();
        assert_eq!(first.timestamp_micros, 0);
        assert_eq!(first.captured_at, now);
        assert_eq!(first.sample_rate, 48_000);
        assert_eq!(first.channels, 2);
        assert_eq!(first.frame_count(), 480);
        assert!(first.samples.iter().all(|&sample| sample == 0.0));
        packets.push(vec![0.0; 960], now, &stats);
        assert_eq!(receiver.try_recv().unwrap().timestamp_micros, 20_000);
        assert_eq!(stats.captured_frames(), 1440);
        assert_eq!(stats.dropped_frames(), 480);

        packets.resumed = true;
        let resumed_at = now + Duration::from_secs(1);
        packets.push(vec![0.0; 960], resumed_at, &stats);
        let resumed = receiver.try_recv().unwrap();
        assert_eq!(resumed.timestamp_micros, 1_020_000);
        assert_eq!(resumed.captured_at, resumed_at);
    }

    #[test]
    fn a_negotiated_idle_stream_is_ready_and_a_disconnect_is_loss() {
        pw::init();
        let (startup, ready) = mpsc::channel();
        let lifecycle = StreamLifecycle {
            mainloop: pw::main_loop::MainLoopRc::new(None).unwrap(),
            shared: Arc::new(CaptureShared::default()),
            startup: Cell::new(Some(startup)),
            started: Cell::new(false),
            connected: Cell::new(false),
            format_ready: Cell::new(false),
        };
        lifecycle.state_changed(StreamState::Connecting, StreamState::Paused);
        assert!(matches!(ready.try_recv(), Err(mpsc::TryRecvError::Empty)));
        lifecycle.format_ready.set(true);
        lifecycle.signal_ready();
        assert!(!ready.try_recv().unwrap().unwrap().pid_excluded);

        lifecycle.state_changed(StreamState::Paused, StreamState::Streaming);
        lifecycle.state_changed(StreamState::Streaming, StreamState::Paused);
        assert_eq!(lifecycle.shared.failure.get(), None);
        lifecycle.state_changed(StreamState::Paused, StreamState::Unconnected);
        assert!(matches!(
            lifecycle.shared.failure.get(),
            Some(SystemAudioFailure::StreamStopped(reason)) if reason.contains("disconnected")
        ));
    }
}

//! Linux system audio capture through PipeWire: one input stream that the
//! owner links to other processes' playback ports.
//!
//! [`SystemAudioCapture`] has the same public API and consumer contract as
//! `system_audio_capture_windows.rs`:
//! - [`SystemAudioCapture::start`] blocks for up to
//!   [`SYSTEM_AUDIO_START_BUDGET`]. Call it from a blocking context, never
//!   directly from an async task.
//! - Every frame is 48 kHz stereo interleaved f32 on a bounded channel.
//!   PipeWire does not date these buffers, so `timestamp_micros` is a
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

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::proxy::ProxyT;
use pw::spa;
use pw::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pw::spa::pod::Pod;
use pw::spa::utils::dict::DictRef;
use pw::stream::{StreamFlags, StreamState};
use pw::types::ObjectType;

use crate::audio::{AudioCaptureStats, AudioFrame};
use crate::linux_sound_output::{SOUND_MONITOR_MARKER, SOUND_MONITOR_NODE_NAME};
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
    /// Playback from Videorc is excluded before making graph links.
    pub(crate) pid_excluded: bool,
}

#[derive(Default)]
struct CaptureShared {
    stats: Arc<AudioCaptureStats>,
    rejected_buffers: AtomicU64,
    failure: SystemAudioFailureSlot,
    stopping: AtomicBool,
    // Orders deliberate stop against terminal failure publication. Packet
    // admission reads the atomic flag without taking this lock.
    stop_gate: Mutex<bool>,
    accept_packets: AtomicBool,
}

impl CaptureShared {
    fn request_stop(&self) {
        let mut gate = self
            .stop_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *gate = true;
        self.stopping.store(true, Ordering::Release);
    }

    fn record_failure_unless_stopping(&self, failure: SystemAudioFailure) -> bool {
        let gate = self
            .stop_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *gate {
            return false;
        }
        self.accept_packets.store(false, Ordering::Release);
        self.failure.record(failure);
        true
    }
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
        let deadline = Instant::now() + SYSTEM_AUDIO_START_BUDGET;
        let owner = thread::Builder::new()
            .name("system-audio-pipewire".into())
            .spawn(move || {
                if let Err(failure) =
                    run_capture(sender, owner_shared, startup_tx.clone(), deadline)
                {
                    let _ = startup_tx.send(Err(failure));
                }
                let _ = done_tx.send(());
            })
            .map_err(|error| {
                SystemAudioFailure::StartFailed(format!("PipeWire capture thread: {error}"))
            })?;
        match startup_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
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
                shared.request_stop();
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
        self.shared.request_stop();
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
            StreamState::Paused | StreamState::Streaming => self.signal_ready(false),
            _ => {}
        }
    }

    fn signal_ready(&self, ports_ready: bool) {
        self.shared.accept_packets.store(
            self.connected.get() && self.format_ready.get(),
            Ordering::Release,
        );
        // An idle desktop may have no links to negotiate a format until the
        // first player appears. Its configured stereo inputs are ready to link.
        if self.connected.get()
            && (self.format_ready.get() || ports_ready)
            && !self.shared.stopping.load(Ordering::Acquire)
            && self.shared.failure.get().is_none()
            && let Some(startup) = self.startup.take()
        {
            self.started.set(true);
            let _ = startup.send(Ok(SystemAudioCaptureInfo { pid_excluded: true }));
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
        // Packet admission stops even when a deliberate stop wins the failure race.
        self.shared.accept_packets.store(false, Ordering::Release);
        self.shared.record_failure_unless_stopping(failure);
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
    fn new(sender: mpsc::SyncSender<AudioFrame>) -> Self {
        Self {
            sender,
            next_frame: 0,
            last_end: None,
            resumed: false,
            bad_buffers: BadBufferRun::default(),
        }
    }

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
            captured_within: None,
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

    fn reject(&mut self, reason: &str, captured_at: Instant, shared: &CaptureShared) {
        shared.rejected_buffers.fetch_add(1, Ordering::Relaxed);
        if self.bad_buffers.bad(captured_at) {
            shared.record_failure_unless_stopping(SystemAudioFailure::StreamStopped(format!(
                "PipeWire capture buffers: {reason}"
            )));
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

/// AF_UNIX returns EAGAIN for a full listen backlog: no connection was
/// queued, and polling that socket for writability would spin. Wait one
/// bounded slice before retrying connect in that case.
fn connect_socket(path: &Path, deadline: Instant, stopping: &AtomicBool) -> io::Result<OwnedFd> {
    let path = path.as_os_str().as_bytes();
    // SAFETY: zero is a valid initial value for sockaddr_un, including its pathname terminator.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path.is_empty() || path.len() >= addr.sun_path.len() || path.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid PipeWire socket path",
        ));
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (dst, &src) in addr.sun_path.iter_mut().zip(path) {
        *dst = src as libc::c_char;
    }
    let len =
        (std::mem::offset_of!(libc::sockaddr_un, sun_path) + path.len() + 1) as libc::socklen_t;
    // SAFETY: socket takes no pointers. Transfer the new descriptor to OwnedFd immediately.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: socket returned a new, valid descriptor with no other owner.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let check_time = || {
        if stopping.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "PipeWire connect cancelled",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "PipeWire connect timed out",
            ));
        }
        Ok(remaining.min(STOP_POLL).as_millis().max(1) as i32)
    };
    let mut pending = false;
    loop {
        let timeout = check_time()?;
        if !pending {
            // SAFETY: addr contains a pathname of len bytes and fd is a live AF_UNIX socket.
            if unsafe { libc::connect(raw, (&raw const addr).cast(), len) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EISCONN) => break,
                Some(libc::EINPROGRESS | libc::EALREADY) => pending = true,
                Some(libc::EAGAIN) => {}
                _ => return Err(error),
            }
        }
        let mut pollfd = libc::pollfd {
            fd: if pending { raw } else { -1 },
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: pollfd is writable for the single entry; a negative fd is ignored.
        let result = unsafe { libc::poll(&mut pollfd, 1, timeout) };
        if result > 0 {
            break;
        }
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    check_time()?;
    let mut error: libc::c_int = 0;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: SO_ERROR returns a c_int in the supplied buffer.
    if unsafe {
        libc::getsockopt(
            raw,
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            (&raw mut error).cast(),
            &mut len,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error));
    }
    Ok(fd)
}

fn eligible_playback(props: &DictRef, own_pid: &str) -> bool {
    props.get("media.class") == Some("Stream/Output/Audio")
        && props.get(SOUND_MONITOR_MARKER) != Some("true")
        && props.get("node.name") != Some(SOUND_MONITOR_NODE_NAME)
        && props.get("application.process.id") != Some(own_pid)
}

struct AudioPort {
    node: u32,
    output: bool,
    index: Option<u32>,
    channel: Option<String>,
    generation: u64,
}

impl AudioPort {
    fn from_props(props: &DictRef) -> Option<Self> {
        if props.get("port.control") == Some("true") {
            return None;
        }
        Some(Self {
            node: props.get("node.id")?.parse().ok()?,
            output: match props.get("port.direction")? {
                "out" => true,
                "in" => false,
                _ => return None,
            },
            index: props.get("port.id").and_then(|id| id.parse().ok()),
            channel: props.get("audio.channel").map(str::to_owned),
            generation: 0,
        })
    }

    fn stereo_side(&self) -> Option<u32> {
        match self.channel.as_deref() {
            Some("FL") => Some(0),
            Some("FR") => Some(1),
            _ => self.index.filter(|&side| side < 2),
        }
    }

    /// Which capture inputs this playback port feeds, in left/right order.
    fn output_sides(&self, single_port: bool) -> [bool; 2] {
        match self.channel.as_deref() {
            Some("LFE" | "LFE2") => [false, false],
            _ if single_port => [true, true],
            Some("FL" | "RL" | "SL" | "FLC" | "RLC" | "FLW") => [true, false],
            Some("FR" | "RR" | "SR" | "FRC" | "RRC" | "FRW") => [false, true],
            Some("MONO" | "FC" | "RC" | "BC") => [true, true],
            _ => [self.index == Some(0), self.index == Some(1)],
        }
    }
}

#[derive(Default)]
struct CaptureGraph {
    capture: Option<u32>,
    // A playback node enters this map only after its full properties arrive.
    playback: HashMap<u32, Option<u32>>,
    other_clients: HashSet<u32>,
    ports: HashMap<u32, AudioPort>,
    next_port_gen: u64,
    dirty: bool,
}

impl CaptureGraph {
    fn set_capture(&mut self, id: u32) {
        if id != pw::constants::ID_ANY && self.capture != Some(id) {
            self.capture = Some(id);
            self.dirty = true;
        }
    }

    fn upsert_port(&mut self, id: u32, mut port: AudioPort) {
        // A global ID can be reused before the next reconcile pass.
        port.generation = self.next_port_gen;
        self.next_port_gen += 1;
        self.ports.insert(id, port);
        self.dirty = true;
    }

    fn update_playback(
        &mut self,
        id: u32,
        client: Option<u32>,
        props: Option<&DictRef>,
        own_pid: &str,
    ) {
        if let Some(props) = props.filter(|p| eligible_playback(p, own_pid)) {
            self.playback.insert(
                id,
                props
                    .get("client.id")
                    .and_then(|v| v.parse().ok())
                    .or(client),
            );
        } else {
            self.playback.remove(&id);
        }
        self.dirty = true;
    }

    fn update_client(&mut self, id: u32, props: Option<&DictRef>, own_pid: &str) {
        if props.is_some_and(|p| {
            p.get("pipewire.sec.pid") != Some(own_pid)
                && p.get("application.process.id") != Some(own_pid)
        }) {
            self.other_clients.insert(id);
        } else {
            self.other_clients.remove(&id);
        }
        self.dirty = true;
    }

    fn remove(&mut self, id: u32) {
        if self.capture == Some(id) {
            self.capture = None;
        }
        self.playback.remove(&id);
        self.other_clients.remove(&id);
        self.ports.retain(|&port, p| port != id && p.node != id);
        self.dirty = true;
    }

    fn inputs(&self) -> impl Iterator<Item = (&u32, &AudioPort)> {
        self.ports
            .iter()
            .filter(move |(_, p)| !p.output && Some(p.node) == self.capture)
    }

    fn desired_links(&self) -> HashSet<LinkKey> {
        let mut links = HashSet::new();
        let inputs: Vec<_> = self.inputs().collect();
        for (&node, &client) in &self.playback {
            if client.is_some_and(|id| !self.other_clients.contains(&id)) {
                continue;
            }
            let outputs: Vec<_> = self
                .ports
                .iter()
                .filter(|(_, p)| p.output && p.node == node)
                .collect();
            let single = outputs.len() == 1;
            for (&src, output) in outputs {
                // PipeWire link-factory sums the linked ports at unity gain,
                // as it does for the existing FC/MONO links on both inputs.
                let sides = output.output_sides(single);
                for &(&dst, input) in &inputs {
                    if let Some(side) = input.stereo_side()
                        && sides[side as usize]
                    {
                        links.insert((
                            LinkEndpoint {
                                id: src,
                                generation: output.generation,
                            },
                            LinkEndpoint {
                                id: dst,
                                generation: input.generation,
                            },
                        ));
                    }
                }
            }
        }
        links
    }
}

const LINK_RETRY_INITIAL_DELAY: Duration = Duration::from_millis(250);
const LINK_RETRY_MAX_DELAY: Duration = Duration::from_secs(2);
const LINK_RETRY_MAX_ATTEMPTS: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LinkEndpoint {
    id: u32,
    generation: u64,
}

type LinkKey = (LinkEndpoint, LinkEndpoint);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkTerminal {
    Removed,
    Errored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinkProxyStatus {
    bound: bool,
    terminal: Option<LinkTerminal>,
}

impl LinkProxyStatus {
    const PENDING: Self = Self {
        bound: false,
        terminal: None,
    };

    fn mark_bound(mut self) -> Self {
        self.bound = true;
        self
    }

    /// Removal before bind is a failed creation. After bind, removal is
    /// ordinary teardown unless an error already explained the proxy. A later
    /// `.removed` must not hide that error before the next reconcile tick.
    fn mark_removed(mut self) -> Self {
        self.terminal = Some(
            if self.bound && self.terminal != Some(LinkTerminal::Errored) {
                LinkTerminal::Removed
            } else {
                LinkTerminal::Errored
            },
        );
        self
    }

    fn mark_error(mut self) -> Self {
        self.terminal = Some(LinkTerminal::Errored);
        self
    }

    fn needs_replacement(self) -> bool {
        self.terminal.is_some()
    }
}

#[derive(Default)]
struct FailedLink {
    attempts: u32,
    // None while a retry is awaiting server confirmation or after exhaustion.
    next_retry: Option<Instant>,
}

impl FailedLink {
    fn due(&self, now: Instant) -> bool {
        self.next_retry.is_some_and(|retry| retry <= now)
    }
}

/// Consecutive failed attempts to make one output/input port pair carry audio.
/// The original creation is attempt one; an exhausted pair stays recorded so
/// the reconcile pass does not retry it on every timer tick.
#[derive(Default)]
struct LinkRetryState {
    failed: HashMap<LinkKey, FailedLink>,
}

impl LinkRetryState {
    fn begin_attempt(&mut self, key: LinkKey, now: Instant) -> bool {
        let Some(failure) = self.failed.get_mut(&key) else {
            return true;
        };
        if !failure.due(now) {
            return false;
        }
        // Preserve the failure count until the server accepts this attempt.
        failure.next_retry = None;
        true
    }

    /// Counts one failed creation (or a created proxy that reported an async
    /// error). Returns true only when this failure first exhausts the budget.
    fn record_failure(&mut self, key: LinkKey, now: Instant) -> bool {
        let failure = self.failed.entry(key).or_default();
        if failure.attempts == LINK_RETRY_MAX_ATTEMPTS {
            return false;
        }
        failure.attempts += 1;
        if failure.attempts == LINK_RETRY_MAX_ATTEMPTS {
            failure.next_retry = None;
            return true;
        }
        let delay =
            (LINK_RETRY_INITIAL_DELAY * (1 << (failure.attempts - 1))).min(LINK_RETRY_MAX_DELAY);
        failure.next_retry = Some(now + delay);
        false
    }

    fn observe_proxy(&mut self, key: LinkKey, status: LinkProxyStatus, now: Instant) -> bool {
        // Binding ends the prior failure run even if this proxy already failed.
        if status.bound {
            self.failed.remove(&key);
        }
        if status.terminal == Some(LinkTerminal::Errored) {
            self.record_failure(key, now)
        } else {
            false
        }
    }

    fn retain_desired(&mut self, desired: &HashSet<LinkKey>) {
        self.failed.retain(|key, _| desired.contains(key));
    }

    fn retry_due(&self, now: Instant) -> bool {
        self.failed.values().any(|failure| failure.due(now))
    }
}

fn warn_if_link_exhausted(key: LinkKey, exhausted: bool) {
    if exhausted {
        tracing::warn!(
            src = key.0.id,
            dst = key.1.id,
            attempts = LINK_RETRY_MAX_ATTEMPTS,
            "PipeWire capture link is still desired but exhausted its retry budget; leaving it unlinked"
        );
    }
}

// Keep each listener ahead of its proxy so its hook is removed first.
struct CaptureLink {
    _listener: pw::proxy::ProxyListener,
    _link: pw::link::Link,
    state: Rc<Cell<LinkProxyStatus>>,
}

fn reconcile_links(
    core: &pw::core::Core,
    graph: &Rc<RefCell<CaptureGraph>>,
    links: &mut HashMap<LinkKey, CaptureLink>,
    retry: &mut LinkRetryState,
    now: Instant,
) {
    let desired = graph.borrow().desired_links();
    retry.retain_desired(&desired);

    links.retain(|&key, link| {
        if !desired.contains(&key) {
            return false;
        }
        let status = link.state.get();
        warn_if_link_exhausted(key, retry.observe_proxy(key, status, now));
        !status.needs_replacement()
    });

    for key @ (src_endpoint, dst_endpoint) in desired {
        let std::collections::hash_map::Entry::Vacant(entry) = links.entry(key) else {
            continue;
        };
        if !retry.begin_attempt(key, now) {
            continue;
        }
        let src = src_endpoint.id;
        let dst = dst_endpoint.id;
        let props = pw::properties::properties! {
            *pw::keys::LINK_OUTPUT_PORT => src.to_string(),
            *pw::keys::LINK_INPUT_PORT => dst.to_string(),
            *pw::keys::LINK_PASSIVE => "true",
            *pw::keys::OBJECT_LINGER => "false",
        };
        match core.create_object::<pw::link::Link>("link-factory", &props) {
            Ok(link) => {
                let state = Rc::new(Cell::new(LinkProxyStatus::PENDING));
                let bound_state = Rc::clone(&state);
                let bound_graph = Rc::clone(graph);
                let removed_state = Rc::clone(&state);
                let error_state = Rc::clone(&state);
                let error_graph = Rc::clone(graph);
                let listener = link
                    .upcast_ref()
                    .add_listener_local()
                    .bound(move |_| {
                        bound_state.set(bound_state.get().mark_bound());
                        bound_graph.borrow_mut().dirty = true;
                    })
                    .removed(move || {
                        removed_state.set(removed_state.get().mark_removed());
                    })
                    .error(move |_, _, error| {
                        error_state.set(error_state.get().mark_error());
                        error_graph.borrow_mut().dirty = true;
                        tracing::warn!(src, dst, error, "PipeWire capture link failed")
                    })
                    .register();
                entry.insert(CaptureLink {
                    _listener: listener,
                    _link: link,
                    state,
                });
            }
            Err(error) => {
                tracing::warn!(src, dst, %error, "PipeWire capture link creation failed");
                warn_if_link_exhausted(key, retry.record_failure(key, now));
            }
        }
    }
}

fn watch_playback(
    core: &pw::core::CoreRc,
    graph: &Rc<RefCell<CaptureGraph>>,
) -> Result<(pw::registry::Listener, pw::registry::RegistryRc), pw::Error> {
    let registry = core.get_registry_rc()?;
    let nodes = Rc::new(RefCell::new(HashMap::new()));
    let clients = Rc::new(RefCell::new(HashMap::new()));
    let own_pid = std::process::id().to_string();
    let listener = registry
        .add_listener_local()
        .global({
            let registry = registry.clone();
            let graph = Rc::clone(graph);
            let nodes = Rc::clone(&nodes);
            let clients = Rc::clone(&clients);
            move |global| {
                let id = global.id;
                match global.type_ {
                    ObjectType::Node
                        if global
                            .props
                            .is_some_and(|props| eligible_playback(props, &own_pid)) =>
                    {
                        // Global properties are a subset. In particular a monitor marker
                        // or an application PID can appear only in the bound node info.
                        let Ok(node) = registry.bind::<pw::node::Node, _>(global) else {
                            return;
                        };
                        let graph = Rc::clone(&graph);
                        let own_pid = own_pid.clone();
                        let client = global
                            .props
                            .and_then(|p| p.get("client.id"))
                            .and_then(|v| v.parse().ok());
                        let listener = node
                            .add_listener_local()
                            .info(move |info| {
                                if info.change_mask().contains(pw::node::NodeChangeMask::PROPS) {
                                    graph.borrow_mut().update_playback(
                                        id,
                                        client,
                                        info.props(),
                                        &own_pid,
                                    );
                                }
                            })
                            .register();
                        nodes.borrow_mut().insert(id, (listener, node));
                    }
                    ObjectType::Client => {
                        // Native playback can inherit its process identity from the client.
                        let Ok(client) = registry.bind::<pw::client::Client, _>(global) else {
                            return;
                        };
                        let graph = Rc::clone(&graph);
                        let own_pid = own_pid.clone();
                        let listener = client
                            .add_listener_local()
                            .info(move |info| {
                                if info
                                    .change_mask()
                                    .contains(pw::client::ClientChangeMask::PROPS)
                                {
                                    graph.borrow_mut().update_client(id, info.props(), &own_pid);
                                }
                            })
                            .register();
                        clients.borrow_mut().insert(id, (listener, client));
                    }
                    ObjectType::Port => {
                        if let Some(port) = global.props.and_then(AudioPort::from_props) {
                            graph.borrow_mut().upsert_port(id, port);
                        }
                    }
                    _ => {}
                }
            }
        })
        .global_remove({
            let graph = Rc::clone(graph);
            move |id| {
                nodes.borrow_mut().remove(&id);
                clients.borrow_mut().remove(&id);
                graph.borrow_mut().remove(id);
            }
        })
        .register();
    Ok((listener, registry))
}

fn run_capture(
    sender: mpsc::SyncSender<AudioFrame>,
    shared: Arc<CaptureShared>,
    startup: Startup,
    deadline: Instant,
) -> Result<(), SystemAudioFailure> {
    let start_failed = SystemAudioFailure::StartFailed;
    let socket = crate::devices::linux_pipewire_socket()
        .ok_or_else(|| start_failed("PipeWire runtime socket is unavailable".into()))?;
    let connection = connect_socket(&socket, deadline, &shared.stopping).map_err(|error| {
        start_failed(format!("PipeWire connect to {}: {error}", socket.display()))
    })?;
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|error| start_failed(format!("PipeWire main loop: {error}")))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|error| start_failed(format!("PipeWire context: {error}")))?;
    let core = context
        .connect_fd_rc(connection, None)
        .map_err(|error| start_failed(format!("PipeWire core connection: {error}")))?;

    let lifecycle = Rc::new(StreamLifecycle {
        mainloop: mainloop.clone(),
        shared,
        startup: Cell::new(Some(startup)),
        started: Cell::new(false),
        connected: Cell::new(false),
        format_ready: Cell::new(false),
    });
    let stream = pw::stream::StreamBox::new(
        &core,
        "videorc-system-audio",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            *pw::keys::MEDIA_CLASS => "Stream/Input/Audio",
            *pw::keys::NODE_NAME => "videorc-system-audio",
            *pw::keys::NODE_LATENCY => "480/48000",
            *pw::keys::NODE_AUTOCONNECT => "false",
            *pw::keys::NODE_DONT_RECONNECT => "true",
            *pw::keys::NODE_ALWAYS_PROCESS => "true",
            *pw::keys::NODE_WANT_DRIVER => "true",
            *pw::keys::APP_NAME => "Videorc",
        },
    )
    .map_err(|error| start_failed(format!("PipeWire capture stream: {error}")))?;

    let graph = Rc::new(RefCell::new(CaptureGraph::default()));
    let _registry = watch_playback(&core, &graph)
        .map_err(|error| start_failed(format!("PipeWire capture registry: {error}")))?;
    // Without PipeWire's real-time process flag every stream callback is
    // delivered on this owner thread's main loop, so packet conversion may
    // allocate and the failure slot may use its mutex there.
    let _stream_listener = stream
        .add_local_listener_with_user_data(CapturePackets::new(sender))
        .state_changed({
            let lifecycle = Rc::clone(&lifecycle);
            let graph = Rc::clone(&graph);
            move |stream, packets, old, new| {
                if matches!(new, StreamState::Paused | StreamState::Streaming) {
                    graph.borrow_mut().set_capture(stream.node_id());
                }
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
                lifecycle
                    .shared
                    .accept_packets
                    .store(false, Ordering::Release);
                if let Some(pod) = param {
                    if format_matches(pod) {
                        lifecycle.format_ready.set(true);
                        lifecycle.signal_ready(false);
                    } else {
                        lifecycle.fail(SystemAudioFailure::UnsupportedFormat(
                            "PipeWire did not negotiate interleaved stereo f32 at 48 kHz".into(),
                        ));
                    }
                }
            }
        })
        .process({
            let shared = Arc::clone(&lifecycle.shared);
            move |stream, packets| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let captured_at = Instant::now();
                if !shared.accept_packets.load(Ordering::Acquire)
                    || shared.stopping.load(Ordering::Acquire)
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
                            packets.push(samples, captured_at, &shared.stats);
                        }
                    }
                    Err(reason) => packets.reject(reason, captured_at, &shared),
                }
            }
        })
        .register()
        .map_err(|error| start_failed(format!("PipeWire stream listener: {error}")))?;

    let timer = mainloop.loop_().add_timer({
        let lifecycle = Rc::clone(&lifecycle);
        let core = core.clone();
        let links = RefCell::new(HashMap::<LinkKey, CaptureLink>::new());
        let retry = RefCell::new(LinkRetryState::default());
        move |_| {
            if lifecycle.shared.stopping.load(Ordering::Acquire)
                || lifecycle.shared.failure.get().is_some()
            {
                lifecycle.mainloop.quit();
                return;
            }
            let now = Instant::now();
            let mut links = links.borrow_mut();
            let mut retry = retry.borrow_mut();
            if !graph.borrow().dirty
                && !links
                    .values()
                    .any(|link| link.state.get().needs_replacement())
                && !retry.retry_due(now)
            {
                return;
            }
            graph.borrow_mut().dirty = false;
            reconcile_links(&core, &graph, &mut links, &mut retry, now);
            let graph = graph.borrow();
            let stereo_ready = [0, 1]
                .into_iter()
                .all(|side| graph.inputs().any(|(_, p)| p.stereo_side() == Some(side)));
            lifecycle.signal_ready(stereo_ready);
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
            StreamFlags::MAP_BUFFERS,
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
    // Quiesce the stream before its listener and packet user data drop.
    if let Err(error) = stream.disconnect() {
        tracing::warn!(%error, "PipeWire capture disconnect failed");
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
    fn a_full_unix_socket_backlog_times_out_and_observes_cancellation() {
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixListener;

        let dir = crate::test_temp_dir::TestTempDir::new("pw");
        let path = dir.join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        // SAFETY: listener owns a bound socket. A Linux backlog of zero admits one client.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let stopping = AtomicBool::new(false);
        let deadline = || Instant::now() + Duration::from_secs(3);
        let _queued = connect_socket(&path, deadline(), &stopping).unwrap();
        let end = Instant::now() + STOP_POLL;
        assert_eq!(
            connect_socket(&path, end, &stopping).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(Instant::now() >= end);
        thread::scope(|scope| {
            let connecting = scope.spawn(|| connect_socket(&path, deadline(), &stopping));
            thread::sleep(STOP_POLL);
            stopping.store(true, Ordering::Release);
            assert_eq!(
                connecting.join().unwrap().unwrap_err().kind(),
                io::ErrorKind::Interrupted
            );
        });
        // Making room in the backlog permits a subsequent connection.
        drop(listener.accept().unwrap());
        stopping.store(false, Ordering::Release);
        assert!(connect_socket(&path, deadline(), &stopping).is_ok());
    }

    #[test]
    fn only_other_audio_playback_can_be_linked() {
        let mut props = pw::properties::properties! {
            "media.class" => "Stream/Output/Audio",
            "application.process.id" => "123",
        };
        let own = "321";
        assert!(eligible_playback(props.dict(), own));
        for (key, value) in [
            (SOUND_MONITOR_MARKER, "true"),
            ("node.name", SOUND_MONITOR_NODE_NAME),
            ("application.process.id", own),
            ("media.class", "Audio/Sink"),
            ("media.class", "Stream/Input/Audio"),
            ("media.class", "Stream/Output/Video"),
        ] {
            let mut excluded = props.clone();
            excluded.insert(key, value);
            assert!(!eligible_playback(excluded.dict(), own), "{key}={value}");
        }
        props.remove("application.process.id");
        props.insert(SOUND_MONITOR_MARKER, "false");
        assert!(eligible_playback(props.dict(), own));
    }

    fn port(node: u32, output: bool, index: u32, channel: &str) -> AudioPort {
        AudioPort {
            node,
            output,
            index: Some(index),
            channel: Some(channel.to_owned()),
            generation: 0,
        }
    }

    fn insert_ports(graph: &mut CaptureGraph, ports: impl IntoIterator<Item = (u32, AudioPort)>) {
        for (id, port) in ports {
            graph.upsert_port(id, port);
        }
    }

    fn graph_link(graph: &CaptureGraph, src: u32, dst: u32) -> LinkKey {
        let endpoint = |id| {
            let port = graph.ports.get(&id).unwrap();
            LinkEndpoint {
                id,
                generation: port.generation,
            }
        };
        (endpoint(src), endpoint(dst))
    }

    fn graph_links(graph: &CaptureGraph, pairs: &[(u32, u32)]) -> HashSet<LinkKey> {
        pairs
            .iter()
            .map(|&(src, dst)| graph_link(graph, src, dst))
            .collect()
    }

    fn test_link(src: u32, dst: u32) -> LinkKey {
        let endpoint = |id| LinkEndpoint { id, generation: 0 };
        (endpoint(src), endpoint(dst))
    }

    fn proxy_status(bound: bool, terminal: Option<LinkTerminal>) -> LinkProxyStatus {
        LinkProxyStatus { bound, terminal }
    }

    #[test]
    fn links_follow_playback_identity_channels_and_removals() {
        let mut graph = CaptureGraph::default();
        insert_ports(
            &mut graph,
            [
                (10, port(1, false, 0, "FR")),
                (11, port(1, false, 1, "FL")),
                (20, port(2, true, 0, "FL")),
                (21, port(2, true, 1, "FR")),
                (22, port(2, false, 0, "MONO")),
                (30, port(3, true, 0, "MONO")),
                (40, port(4, false, 0, "FL")),
            ],
        );
        graph.set_capture(1);
        assert!(graph.desired_links().is_empty());
        graph.playback.insert(2, Some(50));
        assert!(graph.desired_links().is_empty(), "wait for client identity");
        let mut props = pw::properties::properties! { "pipewire.sec.pid" => "321" };
        graph.update_client(50, Some(props.dict()), "321");
        assert!(
            graph.desired_links().is_empty(),
            "self-owned playback client"
        );
        props.insert("pipewire.sec.pid", "123");
        graph.update_client(50, Some(props.dict()), "321");
        graph.playback.insert(3, None);
        assert_eq!(
            graph.desired_links(),
            graph_links(&graph, &[(20, 11), (21, 10), (30, 10), (30, 11)])
        );
        graph.remove(3);
        graph.remove(21);
        assert_eq!(
            graph.desired_links(),
            graph_links(&graph, &[(20, 10), (20, 11)])
        );
        graph.remove(50);
        assert!(graph.desired_links().is_empty());
        graph.remove(2);
        graph.playback.insert(2, None);
        assert!(
            graph.desired_links().is_empty(),
            "reused node ID has no old ports"
        );
        graph.upsert_port(23, port(2, true, 0, "FC"));
        graph.remove(11);
        assert_eq!(graph.desired_links(), graph_links(&graph, &[(23, 10)]));
        graph.remove(1);
        assert!(graph.desired_links().is_empty());
    }

    #[test]
    fn unpositioned_stereo_uses_port_indices_and_center_feeds_both_inputs() {
        let mut graph = CaptureGraph::default();
        graph.set_capture(1);
        graph.playback.insert(2, None);
        insert_ports(
            &mut graph,
            [
                (10, port(1, false, 0, "")),
                (11, port(1, false, 1, "")),
                (20, port(2, true, 1, "UNKNOWN")),
                (21, port(2, true, 0, "")),
                (22, port(2, true, 2, "FC")),
                (23, port(2, true, 3, "MONO")),
            ],
        );
        assert_eq!(
            graph.desired_links(),
            graph_links(
                &graph,
                &[(20, 11), (21, 10), (22, 10), (22, 11), (23, 10), (23, 11)]
            )
        );
    }

    #[test]
    fn surround_rear_and_side_ports_feed_the_corresponding_stereo_inputs() {
        let mut graph = CaptureGraph::default();
        graph.set_capture(1);
        graph.playback.insert(2, None);
        insert_ports(
            &mut graph,
            [
                (10, port(1, false, 0, "FL")),
                (11, port(1, false, 1, "FR")),
                (20, port(2, true, 0, "FL")),
                (21, port(2, true, 1, "FR")),
                (22, port(2, true, 2, "FC")),
                (23, port(2, true, 3, "LFE")),
                (24, port(2, true, 4, "RL")),
                (25, port(2, true, 5, "RR")),
            ],
        );
        let five_one = [(20, 10), (21, 11), (22, 10), (22, 11), (24, 10), (25, 11)];
        assert_eq!(graph.desired_links(), graph_links(&graph, &five_one));

        insert_ports(
            &mut graph,
            [(26, port(2, true, 6, "SL")), (27, port(2, true, 7, "SR"))],
        );
        let mut seven_one = five_one.to_vec();
        seven_one.extend([(26, 10), (27, 11)]);
        assert_eq!(graph.desired_links(), graph_links(&graph, &seven_one));
    }

    #[test]
    fn additional_surround_positions_follow_their_channel_labels() {
        for (channel, sides) in [
            ("FLC", [true, false]),
            ("RLC", [true, false]),
            ("FLW", [true, false]),
            ("FRC", [false, true]),
            ("RRC", [false, true]),
            ("FRW", [false, true]),
            ("RC", [true, true]),
            ("BC", [true, true]),
        ] {
            let port = port(2, true, 2, channel);
            assert_eq!(port.output_sides(false), sides, "{channel}");
            assert_eq!(port.stereo_side(), None, "{channel}");
        }
    }

    #[test]
    fn lfe_is_excluded_even_at_index_zero_or_when_it_is_the_single_port() {
        for channel in ["LFE", "LFE2"] {
            let lfe = port(2, true, 0, channel);
            assert_eq!(lfe.output_sides(false), [false, false], "{channel}");
            assert_eq!(lfe.output_sides(true), [false, false], "{channel}");
        }

        let mut graph = CaptureGraph::default();
        graph.set_capture(1);
        graph.playback.insert(2, None);
        insert_ports(
            &mut graph,
            [
                (10, port(1, false, 0, "FL")),
                (11, port(1, false, 1, "FR")),
                (20, port(2, true, 0, "LFE")),
                (21, port(2, true, 1, "FL")),
                (22, port(2, true, 2, "FR")),
            ],
        );
        assert_eq!(
            graph.desired_links(),
            graph_links(&graph, &[(21, 10), (22, 11)])
        );
    }

    #[test]
    fn link_creation_failures_back_off_from_250_ms_to_two_seconds() {
        let mut retry = LinkRetryState::default();
        let pair = test_link(20, 10);
        let mut now = Instant::now();
        assert!(retry.begin_attempt(pair, now));

        for millis in [250, 500, 1_000, 2_000] {
            assert!(!retry.record_failure(pair, now));
            let early = now + Duration::from_millis(millis - 1);
            assert!(!retry.retry_due(early));
            assert!(!retry.begin_attempt(pair, early));

            now += Duration::from_millis(millis);
            assert!(retry.retry_due(now));
            assert!(retry.begin_attempt(pair, now));
            assert!(!retry.retry_due(now));
            assert!(!retry.begin_attempt(pair, now));
        }
    }

    #[test]
    fn consecutive_async_link_errors_exhaust_only_the_affected_pair() {
        let mut retry = LinkRetryState::default();
        let pair = test_link(20, 10);
        let mut now = Instant::now();
        for attempt in 1..=5 {
            assert!(retry.begin_attempt(pair, now));
            assert!(!retry.observe_proxy(pair, LinkProxyStatus::PENDING, now));
            assert_eq!(
                retry.observe_proxy(pair, proxy_status(false, Some(LinkTerminal::Errored)), now),
                attempt == 5
            );
            assert!(!retry.begin_attempt(pair, now));
            now += Duration::from_secs(2);
            assert_eq!(retry.retry_due(now), attempt < 5);
        }
        assert!(!retry.begin_attempt(pair, now));
        assert!(!retry.record_failure(pair, now), "warn only on exhaustion");
        assert!(retry.begin_attempt(test_link(21, 11), now));
    }

    #[test]
    fn link_retry_recovers_once_the_server_binds_the_proxy() {
        let mut retry = LinkRetryState::default();
        let pair = test_link(20, 10);
        let now = Instant::now();
        assert!(retry.begin_attempt(pair, now));
        assert!(!retry.observe_proxy(pair, proxy_status(false, Some(LinkTerminal::Errored)), now));
        let due = now + Duration::from_millis(250);
        assert!(!retry.begin_attempt(pair, now));
        assert!(retry.begin_attempt(pair, due));
        assert!(!retry.observe_proxy(pair, LinkProxyStatus::PENDING, due));
        assert!(!retry.begin_attempt(pair, due));
        assert!(!retry.observe_proxy(pair, proxy_status(true, None), due));
        assert!(!retry.failed.contains_key(&pair));
        assert!(!retry.retry_due(due));

        assert!(!retry.observe_proxy(pair, proxy_status(false, Some(LinkTerminal::Errored)), due));
        assert!(retry.retry_due(due + Duration::from_millis(250)));
    }

    #[test]
    fn a_bound_confirmation_before_a_same_tick_error_starts_a_new_failure_history() {
        let bound_key = test_link(20, 10);
        let unbound_key = test_link(21, 11);
        let mut retry = LinkRetryState::default();
        let mut now = Instant::now();
        for _ in 0..4 {
            assert!(retry.begin_attempt(bound_key, now));
            assert!(retry.begin_attempt(unbound_key, now));
            assert!(!retry.record_failure(bound_key, now));
            assert!(!retry.record_failure(unbound_key, now));
            now += LINK_RETRY_MAX_DELAY;
        }

        assert!(retry.begin_attempt(bound_key, now));
        assert!(!retry.observe_proxy(
            bound_key,
            proxy_status(true, Some(LinkTerminal::Errored)),
            now
        ));
        assert_eq!(
            retry.failed.get(&bound_key).map(|failure| failure.attempts),
            Some(1),
            "the bound confirmation clears the four earlier failures first"
        );
        assert!(retry.begin_attempt(unbound_key, now));
        assert!(retry.observe_proxy(
            unbound_key,
            proxy_status(false, Some(LinkTerminal::Errored)),
            now
        ));
        assert_eq!(
            retry
                .failed
                .get(&unbound_key)
                .map(|failure| failure.attempts),
            Some(LINK_RETRY_MAX_ATTEMPTS)
        );
        assert!(retry.begin_attempt(bound_key, now + LINK_RETRY_INITIAL_DELAY));
        assert!(!retry.begin_attempt(unbound_key, now + LINK_RETRY_MAX_DELAY));
    }

    #[test]
    fn link_proxy_transitions_keep_an_error_when_removal_follows_it() {
        assert_eq!(
            LinkProxyStatus::PENDING
                .mark_bound()
                .mark_error()
                .mark_removed(),
            proxy_status(true, Some(LinkTerminal::Errored))
        );
        assert_eq!(
            LinkProxyStatus::PENDING
                .mark_bound()
                .mark_removed()
                .mark_error(),
            proxy_status(true, Some(LinkTerminal::Errored))
        );
        assert_eq!(
            LinkProxyStatus::PENDING.mark_removed(),
            proxy_status(false, Some(LinkTerminal::Errored))
        );
        assert_eq!(
            LinkProxyStatus::PENDING.mark_bound().mark_removed(),
            proxy_status(true, Some(LinkTerminal::Removed))
        );
    }

    #[test]
    fn bound_error_then_removed_resets_prior_failures_and_records_attempt_one() {
        let mut retry = LinkRetryState::default();
        let pair = test_link(20, 10);
        let mut now = Instant::now();
        for _ in 0..4 {
            assert!(retry.begin_attempt(pair, now));
            assert!(!retry.record_failure(pair, now));
            now += LINK_RETRY_MAX_DELAY;
        }
        assert!(retry.begin_attempt(pair, now));
        let status = LinkProxyStatus::PENDING
            .mark_bound()
            .mark_error()
            .mark_removed();
        assert!(!retry.observe_proxy(pair, status, now));
        assert_eq!(
            retry.failed.get(&pair).map(|failure| failure.attempts),
            Some(1),
            "bound confirmation clears the four earlier failures before the error is counted"
        );

        let removed_only = test_link(21, 11);
        assert!(retry.begin_attempt(removed_only, now));
        assert!(!retry.record_failure(removed_only, now));
        assert!(!retry.observe_proxy(
            removed_only,
            LinkProxyStatus::PENDING.mark_bound().mark_removed(),
            now
        ));
        assert!(
            !retry.failed.contains_key(&removed_only),
            "a bound removal without an error ends the failure run"
        );

        let removed_then_error = test_link(22, 12);
        for _ in 0..4 {
            assert!(retry.begin_attempt(removed_then_error, now));
            assert!(!retry.record_failure(removed_then_error, now));
            now += LINK_RETRY_MAX_DELAY;
        }
        assert!(retry.begin_attempt(removed_then_error, now));
        assert!(
            !retry.observe_proxy(
                removed_then_error,
                LinkProxyStatus::PENDING
                    .mark_bound()
                    .mark_removed()
                    .mark_error(),
                now
            )
        );
        assert_eq!(
            retry
                .failed
                .get(&removed_then_error)
                .map(|failure| failure.attempts),
            Some(1)
        );

        let unbound_removed = test_link(23, 13);
        for _ in 0..4 {
            assert!(retry.begin_attempt(unbound_removed, now));
            assert!(!retry.record_failure(unbound_removed, now));
            now += LINK_RETRY_MAX_DELAY;
        }
        assert!(retry.begin_attempt(unbound_removed, now));
        assert!(retry.observe_proxy(
            unbound_removed,
            LinkProxyStatus::PENDING.mark_removed(),
            now
        ));
        assert_eq!(
            retry
                .failed
                .get(&unbound_removed)
                .map(|failure| failure.attempts),
            Some(LINK_RETRY_MAX_ATTEMPTS)
        );
    }

    #[test]
    fn a_reused_port_id_gets_a_fresh_retry_budget_without_touching_live_links() {
        let mut graph = CaptureGraph::default();
        graph.set_capture(1);
        graph.playback.insert(2, None);
        insert_ports(
            &mut graph,
            [
                (10, port(1, false, 0, "FL")),
                (11, port(1, false, 1, "FR")),
                (20, port(2, true, 0, "FL")),
                (21, port(2, true, 1, "FR")),
            ],
        );
        let old_key = graph_link(&graph, 20, 10);
        let live_key = graph_link(&graph, 21, 11);
        let mut retry = LinkRetryState::default();
        let now = Instant::now();
        assert!(!retry.record_failure(old_key, now));
        assert!(!retry.record_failure(live_key, now));

        // Remove and recreate global port 20 before the next reconcile pass can
        // retain the desired set. The replacement must not inherit attempt state.
        graph.remove(20);
        graph.upsert_port(20, port(2, true, 0, "FL"));
        let replacement_key = graph_link(&graph, 20, 10);
        assert_ne!(old_key, replacement_key);
        let desired = graph.desired_links();
        assert_eq!(desired, HashSet::from([replacement_key, live_key]));
        retry.retain_desired(&desired);

        assert!(!retry.failed.contains_key(&old_key));
        assert!(!retry.failed.contains_key(&replacement_key));
        assert!(retry.begin_attempt(replacement_key, now));
        assert_eq!(
            retry.failed.get(&live_key).map(|failure| failure.attempts),
            Some(1),
            "an endpoint that stayed live keeps its retry history"
        );
        assert!(!retry.begin_attempt(live_key, now));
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
    fn bad_buffer_threshold_records_loss_only_without_a_stop_request() {
        use crate::system_audio_capture::BAD_BUFFER_LOSS_COUNT;

        for stopping in [true, false] {
            let shared = CaptureShared::default();
            shared.accept_packets.store(true, Ordering::Release);
            let (sender, _receiver) = mpsc::sync_channel(1);
            let mut packets = CapturePackets::new(sender);
            let now = Instant::now();
            for _ in 1..BAD_BUFFER_LOSS_COUNT {
                packets.reject("invalid buffer", now, &shared);
            }
            assert_eq!(shared.failure.get(), None);

            // Simulate a buffer already in flight when shutdown is requested.
            if stopping {
                shared.request_stop();
            }
            packets.reject("invalid buffer", now, &shared);
            let expected = (!stopping).then(|| {
                SystemAudioFailure::StreamStopped("PipeWire capture buffers: invalid buffer".into())
            });
            assert_eq!(shared.failure.get(), expected);
            assert_eq!(shared.accept_packets.load(Ordering::Acquire), stopping);
            assert_eq!(
                shared.rejected_buffers.load(Ordering::Relaxed),
                u64::from(BAD_BUFFER_LOSS_COUNT)
            );
        }
    }

    #[test]
    fn stop_and_failure_publication_are_serialized_by_one_transition() {
        use crate::system_audio_capture::BAD_BUFFER_LOSS_COUNT;
        use std::sync::Barrier;

        for _ in 0..32 {
            let shared = CaptureShared::default();
            shared.accept_packets.store(true, Ordering::Release);
            let barrier = Barrier::new(3);
            let failure = SystemAudioFailure::StreamStopped("capture lost".into());
            thread::scope(|scope| {
                let publisher = scope.spawn(|| {
                    barrier.wait();
                    shared.record_failure_unless_stopping(failure.clone())
                });
                let stopper = scope.spawn(|| {
                    barrier.wait();
                    shared.request_stop();
                });
                barrier.wait();
                let published = publisher.join().unwrap();
                stopper.join().unwrap();
                assert!(shared.stopping.load(Ordering::Acquire));
                assert_eq!(shared.failure.get(), published.then(|| failure.clone()));
                assert_eq!(shared.accept_packets.load(Ordering::Acquire), !published);
            });
        }

        let shared = CaptureShared::default();
        shared.accept_packets.store(true, Ordering::Release);
        let (sender, _receiver) = mpsc::sync_channel(1);
        let mut packets = CapturePackets::new(sender);
        let now = Instant::now();
        for _ in 1..BAD_BUFFER_LOSS_COUNT {
            packets.reject("invalid buffer", now, &shared);
        }
        shared.request_stop();
        packets.reject("invalid buffer", now, &shared);
        assert_eq!(shared.failure.get(), None);
        assert!(shared.accept_packets.load(Ordering::Acquire));
    }

    #[test]
    fn full_frame_channel_counts_drops_and_preserves_the_sample_clock() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let stats = AudioCaptureStats::default();
        let mut packets = CapturePackets::new(sender);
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
        lifecycle.signal_ready(false);
        assert!(ready.try_recv().unwrap().unwrap().pid_excluded);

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

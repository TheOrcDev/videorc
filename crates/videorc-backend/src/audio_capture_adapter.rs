//! Timestamp metadata framing for capture-only FFmpeg workers.
use anyhow::{Context, Result, bail};
use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod plain;
pub(crate) use plain::{SETTLING as BACKUP_SETTLING, open_plain};

const MAX_METADATA_BYTES: usize = 4096;

/// Why a capture worker could not start, so a session can choose between
/// the backup capture and silence (plan 065, A3). A timeout or a missing
/// protocol says nothing about the device; only an inventory that lacks the
/// device means the backup would fail too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkerStartFailureKind {
    /// The device is not in the DirectShow inventory, or its name is
    /// ambiguous there: the backup's `audio=<name>` cannot open it either.
    DeviceNotInInventory,
    /// A probe child (protocol help or device inventory) exceeded its limit.
    ProbeTimedOut,
    /// The worker binary lacks the timestamped capture protocol.
    ProtocolMissing,
}

#[derive(Debug)]
pub(crate) struct WorkerStartError {
    pub kind: WorkerStartFailureKind,
    message: String,
}

impl WorkerStartError {
    fn new(kind: WorkerStartFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(kind: WorkerStartFailureKind, message: &str) -> Self {
        Self::new(kind, message)
    }
}

impl std::fmt::Display for WorkerStartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for WorkerStartError {}

/// The typed start failure inside an error chain, if any.
pub(crate) fn worker_start_failure_kind(error: &anyhow::Error) -> Option<WorkerStartFailureKind> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<WorkerStartError>())
        .map(|failure| failure.kind)
}

fn probe_error(label: &str, error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::TimedOut {
        WorkerStartError::new(
            WorkerStartFailureKind::ProbeTimedOut,
            format!("The capture worker's {label} probe timed out: {error}"),
        )
        .into()
    } else {
        anyhow::Error::new(error).context(format!("The capture worker's {label} probe failed"))
    }
}
const MAX_ANCHORS: usize = 64;
/// A packet whose END is older than this when it reaches the assembler is
/// dropped as stale. `captured_at` is the end of the packet (plan 195 W2: a
/// driver that hands over 500 ms buffers is judged by when the audio was
/// handed over, not by how old its first sample is).
const MAX_CAPTURE_AGE: Duration = Duration::from_millis(100);
/// The Pulse worker (Linux) stamps packets on a busy desktop: FFmpeg's demuxer,
/// pipes and reader threads add tens of ms under load. The session bus gives it
/// `SYSTEM_AUDIO_PLAYOUT_DELAY` (150 ms) to arrive, so the worker must not drop
/// what the bus would still place (retest 150: 37 s of a 12-minute take lost).
///
/// DirectShow (Windows) shares it: every Windows 11 session runs the bus at the
/// same 150 ms, and the bus judges lateness itself. A laptop that stalls for a
/// fifth of a second while it streams (Intel UHD 620, Quick Sync) handed one
/// 20 ms packet over more than 100 ms after its end; the bus, itself running
/// 190 ms behind, would have placed it, and the worker dropped it instead.
const BUS_DEADLINE_MAX_CAPTURE_AGE: Duration = Duration::from_millis(250);

fn max_capture_age(protocol: CaptureProtocol) -> Duration {
    match protocol {
        CaptureProtocol::Pulse | CaptureProtocol::DirectShow => BUS_DEADLINE_MAX_CAPTURE_AGE,
        CaptureProtocol::AvFoundation => MAX_CAPTURE_AGE,
    }
}
/// How old a Pulse microphone's packets steadily are when they arrive (their
/// first sample, by its own stamp). The demuxer stamps back what PulseAudio
/// reports, and past the mix's wait such a microphone was silent: the mix
/// places it later by what is missing ([`AudioCaptureStats::hand_over_age`]).
///
/// A busy computer is late too, but rarely evenly, so only an even stretch
/// counts, and the first one decides. The first packets are left out: Pulse's
/// latency is still settling. The stamps can't tell the two apart (what Pulse
/// reports holds the sound nobody has read yet), so an even busy half second
/// does pass for a slow microphone. That is taken back once the packets have
/// been younger for a while, and never the other way round.
#[derive(Debug, Default)]
struct SteadyAge {
    /// Sound heard while Pulse's latency settles, and of the stretch being
    /// judged.
    settling: Duration,
    stretch: Duration,
    least: Duration,
    most: Duration,
    /// The oldest packet of the even stretch.
    found: Option<Duration>,
    /// The part of the stretch that is as old as `found` says.
    as_old: Duration,
}

const STEADY_AGE_SETTLING: Duration = Duration::from_millis(100);
/// Half a second: a change to such a microphone during a take must fit
/// the second the change may last.
const STEADY_AGE_STRETCH: Duration = Duration::from_millis(500);
const STEADY_AGE_SPREAD: Duration = Duration::from_millis(40);
/// A source that says more than this is not believed.
const STEADY_AGE_MAX: Duration = Duration::from_millis(500);
/// How long the packets must have been younger before the age goes down.
const STEADY_AGE_BACK_STRETCH: Duration = Duration::from_secs(5);
/// How much of that may still be as old: a hiccup, not the microphone.
const STEADY_AGE_BACK_HICCUPS: Duration = Duration::from_millis(100);
/// What a packet of a slow microphone may be late beyond its steady age.
const STEADY_AGE_ALLOWANCE: Duration = Duration::from_millis(100);

impl SteadyAge {
    /// The steady age, when it is found and when it goes down. `length` is the
    /// packet's own.
    fn observe(&mut self, age: Duration, length: Duration) -> Option<Duration> {
        if let Some(found) = self.found {
            return self.observe_younger(age, length, found);
        }
        if self.settling < STEADY_AGE_SETTLING {
            self.settling += length;
            return None;
        }
        if self.stretch.is_zero() {
            (self.least, self.most) = (age, age);
        }
        self.least = self.least.min(age);
        self.most = self.most.max(age);
        self.stretch += length;
        if self.most - self.least > STEADY_AGE_SPREAD || self.most > STEADY_AGE_MAX {
            self.stretch = Duration::ZERO;
            return None;
        }
        if self.stretch < STEADY_AGE_STRETCH {
            return None;
        }
        self.settle(self.most)
    }

    fn settle(&mut self, age: Duration) -> Option<Duration> {
        *self = Self {
            found: Some(age),
            ..Self::default()
        };
        self.found
    }

    /// The oldest packet of a whole stretch in which all but a few were younger
    /// than `found` by more than a steady microphone varies.
    fn observe_younger(
        &mut self,
        age: Duration,
        length: Duration,
        found: Duration,
    ) -> Option<Duration> {
        self.stretch += length;
        if age + STEADY_AGE_SPREAD >= found {
            self.as_old += length;
        } else {
            self.most = self.most.max(age);
        }
        if self.as_old > STEADY_AGE_BACK_HICCUPS {
            // Still that old: the next stretch is judged afresh.
            self.settle(found);
            return None;
        }
        if self.stretch < STEADY_AGE_BACK_STRETCH {
            return None;
        }
        self.settle(self.most)
    }

    /// The age past which a packet is stale.
    fn stale_after(&self, protocol: CaptureProtocol) -> Duration {
        let limit = max_capture_age(protocol);
        self.found
            .map_or(limit, |steady| limit.max(steady + STEADY_AGE_ALLOWANCE))
    }
}

/// The largest PCM record the worker may describe: one second at 48 kHz.
/// Big-buffer DirectShow drivers deliver 500 ms packets (plan 195 W2); the
/// 20 ms the worker asks for is a request, not a contract.
const MAX_PCM_PACKET_FRAMES: usize = 48_000;
/// Five seconds of 48 kHz stereo f32 (1_920_000 bytes). The bound is bytes,
/// not reads: a Pulse stdout read is 10 ms (3840 bytes) and a DirectShow read
/// can be a full second (384 KB), and both share this queue. Issue #985: 64
/// reads held only ~640 ms of Pulse, so a CPU stall overflowed it and the
/// reader tore the microphone worker down.
const RAW_PCM_QUEUE_MAX_BYTES: usize = 5 * MAX_PCM_PACKET_FRAMES * 8;
/// Stderr records waiting on the assembler. Pulse writes one ashowinfo record
/// per 10 ms packet, so 1024 records are 10.24 s. A clock line plus ashowinfo
/// is two records per 10 ms packet, still more than 5.1 s. The age check drops
/// what arrives stale after a stall.
const METADATA_QUEUE_RECORDS: usize = 1024;

#[derive(Debug, Clone, Copy)]
struct PcmDescription {
    sequence: u64,
    pts: i64,
    frames: usize,
}

// These errors quote the record as it came: escaped or cut here, a device
// name in it would no longer match its redaction (`record_assembler_failure`,
// which also bounds them).
fn word_after<'a>(line: &'a str, marker: &str) -> Result<&'a str> {
    line.split_whitespace()
        .find_map(|word| word.strip_prefix(marker.trim()))
        .filter(|word| !word.is_empty())
        .with_context(|| format!("Capture metadata is missing field {marker:?}: {line}"))
}
fn integer(line: &str, marker: &str) -> Result<i64> {
    let word = word_after(line, marker)?;
    word.parse().with_context(|| {
        format!("Capture metadata field {marker:?} has malformed token \"{word}\": {line}")
    })
}

// ashowinfo emits its header and checksum tail in separate log calls. A
// capture-clock record may therefore share that physical line. Retain both
// records in their emitted order; never let a stats substring become a field.
fn metadata_records(line: &str) -> Vec<String> {
    // The DirectShow callback's full-buffer line can land between those calls
    // too: it is cut out, and the records around it are kept.
    if let Some((before, rest)) = line.split_once("real-time buffer")
        && let Some((_, after)) = rest.split_once("frame dropped")
    {
        let mut records = metadata_records(before);
        records.push(WORKER_RTBUFFER_DROP.into());
        records.extend(metadata_records(after));
        return records;
    }
    let mut starts: Vec<(usize, bool)> = Vec::new();
    for (index, _) in line.char_indices() {
        if index != 0 && !line.as_bytes()[index - 1].is_ascii_whitespace() {
            continue;
        }
        let tail = &line[index..];
        if tail.starts_with("VIDEORC_AVF_CLOCK")
            || tail.starts_with("VIDEORC_DSHOW_CLOCK")
            || tail.starts_with(DSHOW_BUFFERS)
        {
            starts.push((index, false));
        } else if tail.starts_with("n:") && line.contains("fmt:") && line.contains("nb_samples:") {
            starts.push((index, true));
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(position, (start, pcm))| {
            let end = starts
                .get(position + 1)
                .map_or(line.len(), |(index, _)| *index);
            if *pcm {
                format!("ashowinfo {}", &line[*start..end])
            } else {
                line[*start..end].to_string()
            }
        })
        .collect()
}

fn parse_pcm_description(line: &str) -> Result<PcmDescription> {
    if line.len() > MAX_METADATA_BYTES || !line.contains("ashowinfo") {
        bail!("Unexpected PCM metadata");
    }
    if word_after(line, "fmt:")? != "flt"
        || integer(line, "channels:")? != 2
        || integer(line, "rate:")? != 48000
    {
        bail!("Capture worker did not normalize PCM to 48 kHz float stereo");
    }
    let frames = usize::try_from(integer(line, "nb_samples:")?)?;
    let sequence = u64::try_from(integer(line, " n:")?)?;
    let pts = integer(line, " pts:")?;
    if frames == 0 || frames > MAX_PCM_PACKET_FRAMES || pts < 0 {
        bail!("Capture worker PCM metadata exceeds its bounded format");
    }
    Ok(PcmDescription {
        sequence,
        pts,
        frames,
    })
}

#[derive(Debug, Clone, Copy)]
struct CaptureAnchor {
    pts_us: i64,
    captured_start: Instant,
    input_duration: Option<Duration>,
    uncertainty: Duration,
    /// How far the packet's own stamp may sit from the PCM sample count.
    stamp_jitter: Duration,
}

/// A legacy DirectShow wave capture filter (field Intel SST microphone) stamps
/// each buffer from the 1 ms system clock at delivery: 1-3 ms of jitter around
/// a constant offset from the sample count, with no drift over 60 s. The PCM
/// interval match allows this much, and the mapping uncertainty carries it.
const DSHOW_STAMP_JITTER: Duration = Duration::from_millis(10);
/// FFmpeg carries those stamps into the PCM `pts` (one packet started 95
/// samples before the previous one ended), so DirectShow PCM is placed on a
/// sample count by `PulseTimeline`; only a stamp more than the jitter allowance
/// late, confirmed by the next buffer at the device's own cadence, is lost
/// audio (`PulseTimeline::place_delivery_stamped`).
const DSHOW_DROPOUT_FRAMES: i64 = DSHOW_STAMP_JITTER.as_millis() as i64 * 48;
/// How far a delivery-stamped packet's smoothed clock may sit past the anchor
/// it matches. After a capture-thread stall the held buffers arrive in a
/// burst whose stamps run ahead of the smoothed count, so each matches the
/// last pre-stall anchor, one packet plus the stall behind. Every anchor maps
/// through the same graph clock, so that extrapolation is as exact as the
/// anchor's own bracket; `max_capture_age`, not this window, decides what a
/// stall within it loses (twice it, so the age check judges first). It follows
/// the DirectShow age limit: at 200 ms against a 250 ms limit, a 210 to 250 ms
/// stall stopped the worker here before the age check could keep its burst.
/// A longer stall's burst runs past the window: see
/// [`DSHOW_STALL_BURST_LIMIT_FRAMES`].
const DSHOW_STALL_ALLOWANCE: Duration =
    Duration::from_millis(2 * BUS_DEADLINE_MAX_CAPTURE_AGE.as_millis() as u64);
/// How much PCM a delivery-stamped burst may drop past the stall allowance
/// before the worker stops. With the backend paused for 2 s (#3214, a real
/// USB microphone, 2026-12-20), the worker's stderr pipe filled, its capture
/// thread blocked on its own clock line, and the held buffers came out in a
/// burst whose PCM lay up to 0.8 s past the last pre-stall anchor: the
/// window stopped the worker, and the session lost 4 s to the reopen. That
/// audio is stale: inside the window the age check drops it too. So a packet
/// past the window, or older than every anchor the ring still holds, is
/// dropped as lost audio. Its count still
/// advances, and the clock maps again once the count reaches the anchors the
/// burst brought. A clock whose PCM never comes back inside the window is
/// broken, and stops the worker after this much.
const DSHOW_STALL_BURST_LIMIT_FRAMES: u64 = 5 * 48_000;
/// How far a delivery-stamped count may run ahead of its stamps and still be
/// pulled back by dropping PCM. A capture thread that hands two buffers over
/// late at the device's cadence reads as lost audio, and the count jumps.
/// When the thread catches up, the stamps sit that jump behind the count.
/// Re-anchoring the clock there kept the count ahead for good: on the Iris Xe
/// laptop's Cirrus Logic microphone at 1080p (#3214, test 6), the count crept
/// ahead of real time until the bus dropped 4.5 s as ahead of its cap and
/// re-anchored the microphone with 2 s of silence. The packets the count ran
/// ahead by are dropped instead. Past this the stamps stepped (a clock change,
/// not a hand-over), and the clock re-anchors on them.
const DSHOW_REALIGN_LIMIT_FRAMES: i64 = DSHOW_STALL_ALLOWANCE.as_millis() as i64 * 48;
/// How far a delivery-stamped clock follows stamps that sit before the count,
/// per packet: 2 frames (2 ms a second at 20 ms packets), twenty times a bad
/// sound card's drift. Stamps before the count mean the count ran ahead: a
/// hand-over it read as lost audio. Slewed back at the Pulse rate (1 ms a
/// packet), the clock swallowed a slow catch-up whole, and the count stayed
/// ahead (16 ms of a 196 ms jump after a 200 ms stall drained 16 ms a buffer);
/// at this rate the stamps pass the allowance, and the packets the count ran
/// ahead by are dropped ([`DSHOW_REALIGN_LIMIT_FRAMES`]). Stamps after the
/// count still pull the clock at the Pulse rate.
const DSHOW_SLEW_BACK_FRAMES: i64 = 2;
/// The record `metadata_records` makes of a worker stderr line saying that
/// FFmpeg's DirectShow callback refused a packet because its real-time buffer
/// (`-rtbufsize`) was full (#3214). Such a packet never gets a clock record:
/// FFmpeg writes those as its demuxer thread reads each packet, so only this
/// line tells a full buffer in the worker from audio the driver lost.
const WORKER_RTBUFFER_DROP: &str = "VIDEORC_WORKER_NOTE rtbuffer-drop";
/// What the patched worker prints when the DirectShow capture filter has chosen
/// its allocator: how many buffers it fills in turn, and their size. Audio is
/// lost, and nothing reports it, once a held-off capture thread leaves all of
/// them full (#3214).
const DSHOW_BUFFERS: &str = "VIDEORC_DSHOW_BUFFERS";

/// The worker names the check a refused packet failed (`reason=wall-bracket
/// sample_100ns=...`). A field stop 32 s into an idle session carried no
/// reason, so it could not be told from a broken device. Bounded, printable.
fn dshow_invalid_detail(line: &str) -> String {
    let Some((_, detail)) = line.split_once("VIDEORC_DSHOW_CLOCK_INVALID") else {
        return String::new();
    };
    let detail: String = detail
        .trim()
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(200)
        .collect();
    if detail.is_empty() {
        String::new()
    } else {
        format!(" ({detail})")
    }
}

const WALL_TOLERANCE_NS: u128 = 5_000_000;
const WALL_STEP_NS: u128 = 50_000_000;
const WALL_STEP_STREAK: u8 = 3;
const WALL_BRACKET_BUDGET: Duration = Duration::from_millis(1);
const PULSE_WALL_CHECK_INTERVAL: Duration = Duration::from_secs(1);

struct ClockPair {
    monotonic: Instant,
    host_ns: Option<u64>,
    wall_ns: i128,
    uncertainty: Duration,
}

/// How far wall has drifted from the pair's linear prediction.
fn wall_offset_ns(pair: &ClockPair, now: Instant, wall_ns: i128) -> i128 {
    let expected = pair.wall_ns + now.saturating_duration_since(pair.monotonic).as_nanos() as i128;
    wall_ns - expected
}

/// Midpoint of a mono → wall → mono bracket. `None` when the two monotonic
/// reads are more than 1 ms apart (preemption): skip the check, do not stop.
fn bracket_wall_sample(before: Instant, wall_ns: i128, after: Instant) -> Option<(Instant, i128)> {
    let uncertainty = after.checked_duration_since(before)?;
    if uncertainty > WALL_BRACKET_BUDGET {
        return None;
    }
    Some((before + uncertainty / 2, wall_ns))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WallOffsetKind {
    Steady,
    Drift,
    Step,
}

fn classify_wall_offset(offset_ns: i128) -> WallOffsetKind {
    let abs = offset_ns.unsigned_abs();
    if abs <= WALL_TOLERANCE_NS {
        WallOffsetKind::Steady
    } else if abs > WALL_STEP_NS {
        WallOffsetKind::Step
    } else {
        WallOffsetKind::Drift
    }
}

/// Confirms a real clock step: one offset past 50 ms, or three consecutive
/// drifts past the 5 ms tolerance. A confirmed step re-takes the pair.
#[derive(Default)]
struct WallStepWatch {
    consecutive_drifts: u8,
}

impl WallStepWatch {
    fn observe(&mut self, kind: WallOffsetKind) -> bool {
        match kind {
            WallOffsetKind::Steady => {
                self.consecutive_drifts = 0;
                false
            }
            WallOffsetKind::Step => {
                self.consecutive_drifts = 0;
                true
            }
            WallOffsetKind::Drift => {
                self.consecutive_drifts = self.consecutive_drifts.saturating_add(1);
                if self.consecutive_drifts >= WALL_STEP_STREAK {
                    self.consecutive_drifts = 0;
                    true
                } else {
                    false
                }
            }
        }
    }
}

impl ClockPair {
    fn sample_wall_now() -> Option<(Instant, i128)> {
        for _ in 0..3 {
            let before = Instant::now();
            let wall_ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos() as i128;
            let after = Instant::now();
            if let Some(sample) = bracket_wall_sample(before, wall_ns, after) {
                return Some(sample);
            }
        }
        None
    }
    fn instant_from_wall(&self, wall_ns: i128) -> Result<Instant> {
        let delta = wall_ns - self.wall_ns;
        let duration = Duration::from_nanos(u64::try_from(delta.unsigned_abs())?);
        if delta >= 0 {
            self.monotonic.checked_add(duration)
        } else {
            self.monotonic.checked_sub(duration)
        }
        .context("Capture wall clock is outside the monotonic range")
    }
    fn instant_from_host(&self, host_ns: u64) -> Result<Instant> {
        let origin = self.host_ns.context("Host clock mapping unavailable")?;
        if host_ns >= origin {
            self.monotonic
                .checked_add(Duration::from_nanos(host_ns - origin))
        } else {
            self.monotonic
                .checked_sub(Duration::from_nanos(origin - host_ns))
        }
        .context("Capture clock lies outside the monotonic time range")
    }
}

fn avf_anchor(line: &str, clock: &ClockPair) -> Result<CaptureAnchor> {
    if line.len() > MAX_METADATA_BYTES || integer(line, "version=")? != 1 {
        bail!("Unsupported AVFoundation capture clock metadata");
    }
    let pts_us = integer(line, "pts_us=")?;
    let host = u64::try_from(integer(line, "host_ns=")?)?;
    let callback = u64::try_from(integer(line, "callback_ns=")?)?;
    let frames = u64::try_from(integer(line, "frames=")?)?;
    let rate = u64::try_from(integer(line, "rate=")?)?;
    if pts_us < 0
        || frames == 0
        || !(8000..=384000).contains(&rate)
        || callback < host
        || callback - host > 100_000_000
    {
        bail!("AVFoundation capture clock is stale or malformed");
    }
    let duration = Duration::from_secs_f64(frames as f64 / rate as f64);
    if duration > MAX_CAPTURE_AGE {
        bail!("AVFoundation capture packet exceeds the latency budget");
    }
    Ok(CaptureAnchor {
        pts_us,
        captured_start: clock.instant_from_host(host)?,
        input_duration: Some(duration),
        uncertainty: clock.uncertainty,
        stamp_jitter: Duration::ZERO,
    })
}

fn dshow_anchor(line: &str, clock: &ClockPair) -> Result<CaptureAnchor> {
    if line.len() > MAX_METADATA_BYTES || integer(line, "version=")? != 1 {
        bail!("Unsupported DirectShow capture clock metadata");
    }
    let sample = integer(line, "sample_100ns=")?;
    let graph = integer(line, "graph_100ns=")?;
    let before = integer(line, "wall_before_100ns=")?;
    let after = integer(line, "wall_after_100ns=")?;
    let bytes = integer(line, "bytes=")?;
    let frames = integer(line, "frames=")?;
    let rate = integer(line, "rate=")?;
    let channels = integer(line, "channels=")?;
    let bits = integer(line, "bits=")?;
    let format = integer(line, "format=")?;
    // The callback may run up to one second after the packet's first sample
    // (a 500 ms driver buffer, plan 195 W2); the age check judges delivery.
    if sample < 0
        || graph < sample
        || graph - sample > 10_000_000
        || before <= 0
        || after < before
        || after - before > 10_000
        || !(8000..=384000).contains(&rate)
        || !(1..=32).contains(&channels)
        || frames <= 0
        // Up to one second per packet (plan 195 W2); the age check judges it.
        || frames > rate
        || !((format == 1 && [8, 16, 24, 32].contains(&bits))
            || (format == 3 && [32, 64].contains(&bits)))
        || bytes != frames * channels * (bits / 8)
    {
        bail!("DirectShow capture clock or PCM shape is invalid");
    }
    // The worker brackets the graph read before logging; log/pipe delay never
    // enters the mapping. Include both sampling brackets and a conservative
    // one-microsecond PreciseFileTime resolution allowance.
    let uncertainty = clock.uncertainty
        + Duration::from_nanos((after - before) as u64 * 100)
        + Duration::from_micros(1);
    if uncertainty > Duration::from_millis(2) {
        bail!("DirectShow clock mapping exceeds its two-millisecond uncertainty budget");
    }
    let midpoint_ns = (i128::from(before) + i128::from(after)) * 50;
    let callback = clock.instant_from_wall(midpoint_ns)?;
    let captured_start = callback
        .checked_sub(Duration::from_nanos((graph - sample) as u64 * 100))
        .context("DirectShow clock offset overflow")?;
    Ok(CaptureAnchor {
        pts_us: sample / 10,
        captured_start,
        input_duration: Some(Duration::from_secs_f64(frames as f64 / rate as f64)),
        uncertainty: uncertainty + DSHOW_STAMP_JITTER,
        stamp_jitter: DSHOW_STAMP_JITTER,
    })
}

/// Linux (release test 147, plan 0001): the stock FFmpeg pulse demuxer
/// stamps every packet with the wall clock at its first sample (`-wallclock
/// 1`, the default: `av_gettime()` less the latency PulseAudio reports), and
/// `-copyts` keeps that through `aresample` into `ashowinfo`'s `pts` in
/// 1/48000 s. So each PCM record carries its own capture clock and becomes
/// its own anchor: there is no separate clock record as the patched
/// AVFoundation and DirectShow workers print.
const PULSE_CLOCK_UNCERTAINTY: Duration = Duration::from_millis(20);
/// A pulse stamp this far past the expected capture instant is a real
/// dropout (an overrun lost audio): the count and the clock jump together.
const PULSE_DROPOUT_FRAMES: i64 = 960;
/// How far the capture instant may move toward a packet's stamp per packet:
/// 1 ms per 10 ms packet, far faster than any device drift and well inside
/// `CaptureClock`'s 10 ms continuity check.
const PULSE_SLEW_FRAMES: i64 = 48;

/// Places pulse packets on a sample count and a capture clock (release test
/// 147, plan 0001). The demuxer's stamps are smoothed wall-clock readings:
/// on ogre they jittered by a couple of milliseconds from packet to packet
/// (one started 85 samples before the previous one ended) and, under encode
/// load, jumped by more than 10 ms. Taken raw, the first is a "regressed"
/// sequence and the second a "discontinuous" clock. So samples are counted
/// contiguously, and each packet's capture instant is its position plus an
/// offset that slews toward the packet's own stamp by at most
/// `PULSE_SLEW_FRAMES`: jitter averages out, drift between the sound card and
/// the wall clock is followed, and only a stamp more than
/// `PULSE_DROPOUT_FRAMES` past the expected instant (lost audio) moves the
/// count and the clock forward together.
#[derive(Debug, Default)]
struct PulseTimeline {
    next: Option<i64>,
    offset: Option<i64>,
    /// The last delivery-stamped packet's stamp and lateness, for
    /// [`Self::place_delivery_stamped`].
    previous_late: Option<(i64, i64)>,
    /// Frames the delivery-stamped count jumped for lost audio and has not
    /// yet given back, by dropping a packet or slewing the clock back: all
    /// that may be realigned ([`DSHOW_REALIGN_LIMIT_FRAMES`]). A first stamp
    /// a little late, with no loss behind it, re-anchors the clock as before
    /// instead of dropping audio 3 s into a take (USB microphone,
    /// 2026-12-21).
    lead: i64,
    /// Packets the worker said it dropped ([`WORKER_RTBUFFER_DROP`]) that no
    /// jump has accounted for yet. That audio is gone, not late, so the jump
    /// over it leaves no `lead`: 47 of them in a 2 s pause (#3214) would let
    /// 0.9 s of good audio be dropped at any later early stamp. The worker
    /// prints a drop at once, ahead of the packets still queued in its full
    /// buffer, so drops of several gaps can be waiting here before the first
    /// of them, and even before the first packet: each jump takes its own.
    worker_drops: i64,
    /// What [`Self::place_delivery_stamped`] decided, for the worker's
    /// interval diagnostics line.
    delivery: DeliveryPlacementCounts,
}

/// How delivery-stamped DirectShow packets were placed (#3214). A field
/// bundle showed the worker stopping without saying what its timeline had
/// done; these say it on the interval line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DeliveryPlacementCounts {
    /// Late past the allowance, not (yet) confirmed: counted on, clock held.
    held_late: u64,
    /// Confirmed lost audio: the count jumped with the clock.
    lost: u64,
    /// Stamps fell more than the allowance behind the count, by up to
    /// [`DSHOW_REALIGN_LIMIT_FRAMES`]: the packet was dropped, and the count
    /// stayed where it was.
    realigned: u64,
    /// Stamps fell further behind the count than that: the clock was
    /// re-anchored on the stamp.
    resynced: u64,
}

impl PulseTimeline {
    /// The packet's sample position and the stamp (1/48000 s, wall clock) of
    /// its capture instant.
    fn place(&mut self, stamp: i64, frames: usize) -> (i64, i64) {
        self.place_within(stamp, frames, PULSE_DROPOUT_FRAMES)
    }

    /// [`Self::place`] with the stamp lateness that counts as lost audio.
    /// DirectShow reuses this timeline (plan 046 amendment 2026-10-28): FFmpeg
    /// carries a delivery-stamped wave buffer's stamp into the PCM `pts`.
    fn place_within(&mut self, stamp: i64, frames: usize, dropout_frames: i64) -> (i64, i64) {
        let (position, offset) = match (self.next, self.offset) {
            (Some(next), Some(offset)) => {
                let late = stamp - (next + offset);
                if late > dropout_frames {
                    // Audio was lost: the gap goes into the count, and the
                    // clock moves with it, so both stay continuous.
                    (next + late, offset)
                } else {
                    let target = stamp - next;
                    (
                        next,
                        offset + (target - offset).clamp(-PULSE_SLEW_FRAMES, PULSE_SLEW_FRAMES),
                    )
                }
            }
            _ => (stamp, 0),
        };
        self.offset = Some(offset);
        self.next = Some(position + frames as i64);
        (position, position + offset)
    }

    /// [`Self::place_within`] for delivery-stamped DirectShow buffers: a
    /// stamp more than `dropout_frames` late is lost audio only once the next
    /// buffer confirms it at the device's own cadence. A capture thread that
    /// stalls under load (field: the MP4 finalization after a take) hands
    /// over the buffers the driver held in a burst, their stamps a
    /// millisecond apart. Counted as lost audio on the first of them, a 40 ms
    /// stall became a silence gap, put every later sample 40 ms late, and
    /// left the burst's stamps so far behind the count that the worker
    /// stopped ("PCM lies outside its captured packet clock interval"). Lost
    /// audio keeps every later stamp late at a normal cadence; a burst drains
    /// back to on time.
    ///
    /// The clock only slews toward stamps within the allowance (#3214, the
    /// Iris Xe laptop's Cirrus Logic microphone at 1080p). Such a filter
    /// stamps a buffer when its capture thread hands it over, so a stamp
    /// past the allowance says when the thread ran, not when the audio was
    /// captured:
    /// - A late stamp the next buffer has not confirmed (a burst, or the
    ///   first buffer after lost audio) is counted on and leaves the clock
    ///   where it was. Slewed 1 ms toward each one, a 300 ms stall's burst
    ///   left the clock 15 ms ahead of the count once the thread caught up.
    /// - A stamp more than the allowance before the count means the count ran
    ///   ahead of the device: a capture thread that handed over buffers 15 ms
    ///   late for a while reads as lost audio at the device's own cadence,
    ///   and the count moves on. When the thread catches up, the packet is
    ///   dropped (`None`) and the count stays where it was, until the stamps
    ///   are back within the allowance or the jump is given back
    ///   ([`DSHOW_REALIGN_LIMIT_FRAMES`]); with no jump to give back, the
    ///   clock re-anchors on the stamp.
    ///   Slewing back 1 ms a packet put each packet's end past the moment its
    ///   PCM was read, and the worker stopped ("PCM is ahead of its capture
    ///   clock"); the microphone was silent for 7–9 s until the session
    ///   opened it again. Re-anchoring the clock instead kept the count ahead
    ///   of real time, until the bus dropped the microphone's audio.
    fn place_delivery_stamped(
        &mut self,
        stamp: i64,
        frames: usize,
        dropout_frames: i64,
    ) -> Option<(i64, i64)> {
        let (Some(next), Some(offset)) = (self.next, self.offset) else {
            self.previous_late = Some((stamp, 0));
            return Some(self.place_within(stamp, frames, dropout_frames));
        };
        let late = stamp - (next + offset);
        let previous = self.previous_late.replace((stamp, late));
        if late > dropout_frames {
            let confirmed = previous.is_some_and(|(previous_stamp, previous_late)| {
                previous_late > dropout_frames
                    && stamp - previous_stamp >= frames as i64 - dropout_frames
            });
            if confirmed {
                self.delivery.lost += 1;
                let packet = frames as i64;
                let dropped =
                    ((late + dropout_frames.min(packet / 2)) / packet).clamp(0, self.worker_drops);
                self.worker_drops -= dropped;
                self.lead += (late - dropped * packet).max(0);
                return Some(self.place_within(stamp, frames, dropout_frames));
            }
            self.delivery.held_late += 1;
            self.next = Some(next + frames as i64);
            return Some((next, next + offset));
        }
        if late < -dropout_frames {
            if -late <= DSHOW_REALIGN_LIMIT_FRAMES && 2 * self.lead >= frames as i64 {
                self.delivery.realigned += 1;
                self.lead -= frames as i64;
                // A packet over 20 ms can be more than the count ran ahead
                // by. The clock takes the rest: left to the stamps, it would
                // read as lost audio and leave a hole.
                let over = late + frames as i64;
                if over > dropout_frames {
                    self.offset = Some(offset + over);
                }
                return None;
            }
            self.delivery.resynced += 1;
            self.lead = 0;
            self.offset = Some(stamp - next);
            self.next = Some(next + frames as i64);
            return Some((next, stamp));
        }
        let slew = late.clamp(-DSHOW_SLEW_BACK_FRAMES, PULSE_SLEW_FRAMES);
        if slew < 0 && self.lead > 0 {
            self.lead = (self.lead + slew).max(0);
        }
        let offset = offset + slew;
        self.offset = Some(offset);
        self.next = Some(next + frames as i64);
        Some((next, next + offset))
    }
}

/// The newest stamp (1/48000 s, wall clock) a pulse packet of `frames` can
/// carry when it reaches the worker at wall time `wall_now` (1/48000 s): its
/// last sample cannot be later than its arrival. After a stall long enough to
/// overrun the Pulse stream, the demuxer's stamps (wall clock less the latency
/// Pulse reports) ran up to ~17 ms past the packets' arrival for a while (ends
/// 27 ms past it on ogre). Their capture instants then crossed the 20 ms
/// `PULSE_CLOCK_UNCERTAINTY`, `CaptureClock` stopped the worker as "PCM is
/// ahead of its capture clock" and the microphone stayed silent for the rest
/// of the session (retest 151: 27 minutes of a 30-minute soak).
fn latest_pulse_stamp_at(wall_now: i64, frames: usize) -> i64 {
    wall_now.saturating_sub(frames as i64)
}

/// [`latest_pulse_stamp_at`] for a packet arriving at `now`, read through the
/// same wall/monotonic pair that maps its anchor back to an `Instant`.
fn latest_pulse_stamp(clock: &ClockPair, now: Instant, frames: usize) -> i64 {
    let wall_now_ns =
        clock.wall_ns + now.saturating_duration_since(clock.monotonic).as_nanos() as i128;
    let wall_now = i64::try_from(wall_now_ns * 48_000 / 1_000_000_000).unwrap_or(i64::MAX);
    latest_pulse_stamp_at(wall_now, frames)
}

/// A pulse packet's anchor: its counted sample position, captured at the
/// wall-clock stamp `PulseTimeline::place` gave it. Both in 1/48000 s.
fn pulse_anchor(
    position: i64,
    stamp: i64,
    frames: usize,
    clock: &ClockPair,
) -> Result<CaptureAnchor> {
    let micros = |pts: i64| -> Result<i64> {
        Ok(i64::try_from(
            i128::from(pts)
                .checked_mul(1_000_000)
                .context("Pulse capture timestamp overflow")?
                / 48_000,
        )?)
    };
    let captured_start = clock.instant_from_wall(i128::from(micros(stamp)?) * 1_000)?;
    Ok(CaptureAnchor {
        pts_us: micros(position)?,
        captured_start,
        input_duration: Some(Duration::from_secs_f64(frames as f64 / 48_000.0)),
        uncertainty: clock.uncertainty + PULSE_CLOCK_UNCERTAINTY,
        stamp_jitter: Duration::ZERO,
    })
}

/// Which capture protocol a worker speaks: how its PCM gets a capture time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureProtocol {
    /// Patched macOS FFmpeg: `VIDEORC_AVF_CLOCK` records.
    AvFoundation,
    /// The Windows capture worker: `VIDEORC_DSHOW_CLOCK` records.
    DirectShow,
    /// Stock Linux FFmpeg `-f pulse`: wall-clock PCM timestamps.
    Pulse,
}

struct CaptureClock {
    anchors: VecDeque<CaptureAnchor>,
    last_sequence: Option<u64>,
    first_pts: Option<i64>,
    last_end_pts: Option<i64>,
    /// Delivery-stamped packets mapped past the moment their PCM was read.
    ahead: AheadClamps,
    /// PCM frames dropped in a row after a capture stall
    /// ([`DSHOW_STALL_BURST_LIMIT_FRAMES`]).
    stall_run_frames: u64,
}

/// Delivery-stamped packets whose mapped end lay past the moment their PCM
/// was read, by more than the anchor's uncertainty, and how far (#3214).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct AheadClamps {
    packets: u64,
    max: Duration,
}
impl CaptureClock {
    fn push(&mut self, anchor: CaptureAnchor) -> Result<()> {
        if let Some(previous) = self.anchors.back() {
            if anchor.pts_us <= previous.pts_us || anchor.captured_start <= previous.captured_start
            {
                // A delivery-stamped DirectShow buffer is stamped from a 1 ms
                // clock: after a capture-thread stall the held buffers arrive
                // in a burst, two in the same millisecond (Intel SST, a 250 ms
                // stall). The second adds nothing to the mapping; its PCM
                // matches the anchor before it, as a burst's PCM already does
                // (`DSHOW_STALL_ALLOWANCE`). A device clock that really runs
                // backwards is more than one jitter allowance behind. Both
                // clocks must stay within it: an anchor that advances its
                // stamp while its mapped start falls back further is stale
                // audio, not a burst, and a repeated stamp whose mapped start
                // jumps ahead further than it is a stuck stamp.
                let jitter = anchor.stamp_jitter;
                let start_gap = previous
                    .captured_start
                    .saturating_duration_since(anchor.captured_start)
                    .max(
                        anchor
                            .captured_start
                            .saturating_duration_since(previous.captured_start),
                    );
                if !jitter.is_zero()
                    && (anchor.pts_us - previous.pts_us).unsigned_abs() <= jitter.as_micros() as u64
                    && start_gap <= jitter
                {
                    return Ok(());
                }
                bail!("Capture clock regressed");
            }
            let device_delta = Duration::from_micros((anchor.pts_us - previous.pts_us) as u64);
            let monotonic_delta = anchor
                .captured_start
                .duration_since(previous.captured_start);
            if device_delta.abs_diff(monotonic_delta) > Duration::from_millis(10) {
                bail!("Capture clock mapping is discontinuous");
            }
        }
        self.anchors.push_back(anchor);
        while self.anchors.len() > MAX_ANCHORS {
            self.anchors.pop_front();
        }
        Ok(())
    }
    /// [`Self::interval_at`] for a packet whose own `pts` is its stamp (the
    /// AVFoundation and Pulse workers); the assembler calls `interval_at`.
    #[cfg(test)]
    fn interval(&mut self, packet: PcmDescription, now: Instant) -> Result<(u64, Instant)> {
        self.interval_at(packet, packet.pts, now)
    }

    /// [`Self::map_at`] for a packet the clock must map: in a test, a dropped
    /// packet is an error.
    #[cfg(test)]
    fn interval_at(
        &mut self,
        packet: PcmDescription,
        clock_pts: i64,
        now: Instant,
    ) -> Result<(u64, Instant)> {
        self.map_at(packet, clock_pts, now)?
            .context("PCM was dropped after a capture stall")
    }

    /// `packet.pts` is the sample-count position; `clock_pts` (same 1/48000 s
    /// scale) is the stamp matched against the capture clock anchors. They
    /// differ only for DirectShow, whose stamps `PulseTimeline` smooths.
    /// `None`: a delivery-stamped packet dropped after a capture stall
    /// ([`DSHOW_STALL_BURST_LIMIT_FRAMES`]); its count and sequence advance.
    fn map_at(
        &mut self,
        packet: PcmDescription,
        clock_pts: i64,
        now: Instant,
    ) -> Result<Option<(u64, Instant)>> {
        if self.last_sequence.is_none() && packet.sequence != 0 {
            bail!("Initial PCM metadata is missing");
        }
        if self
            .last_sequence
            .is_some_and(|last| packet.sequence != last + 1)
            || self.last_end_pts.is_some_and(|end| packet.pts < end)
        {
            bail!("Capture PCM metadata sequence regressed or skipped an interval");
        }
        // i128: a Linux pulse PTS is the wall clock in 1/48000 s (about 9e13),
        // so the microsecond product overflows i64 (release test 147).
        let pts_us = i64::try_from(i128::from(clock_pts) * 1_000_000 / 48000)
            .context("PCM timestamp overflow")?;
        let Some(anchor) = self
            .anchors
            .iter()
            .rev()
            .find(|anchor| anchor.pts_us <= pts_us + 25)
            .copied()
        else {
            // Every anchor left is newer than this PCM: a delivery-stamped
            // burst pushed its held buffers' late stamps past the last
            // pre-stall anchor, and the ring has let that one go.
            if self
                .anchors
                .front()
                .is_some_and(|anchor| !anchor.stamp_jitter.is_zero())
            {
                return self
                    .drop_after_stall(packet, "PCM has no exact capture clock anchor".into());
            }
            bail!("PCM has no exact capture clock anchor");
        };
        // PCM may start up to one packet after its anchor (plus 25 µs of
        // resampler slack). A 500 ms DirectShow packet (plan 195 W2) is as
        // valid as a 10 ms one; only an anchor of unknown length keeps the
        // 100 ms bound. A delivery-stamped DirectShow packet widens both sides
        // by its stamp jitter.
        let delta_us = pts_us - anchor.pts_us;
        let slack_us = anchor.stamp_jitter.as_micros() as i64 + 25;
        let stall_allowance_us = if anchor.stamp_jitter.is_zero() {
            0
        } else {
            DSHOW_STALL_ALLOWANCE.as_micros() as i64
        };
        let max_delta_us = anchor
            .input_duration
            .map_or(100_000, |duration| duration.as_micros() as i64)
            + slack_us
            + stall_allowance_us;
        if delta_us < -slack_us || delta_us > max_delta_us {
            let reason = format!(
                "PCM lies outside its captured packet clock interval (pcm at {pts_us} us is {delta_us} us past its anchor at {} us; allowed -{slack_us}..{max_delta_us} us for a {}-frame packet)",
                anchor.pts_us, packet.frames
            );
            // A delivery-stamped burst past the stall allowance is stale
            // audio, not a broken clock (#3214).
            if stall_allowance_us > 0 && delta_us > max_delta_us {
                return self.drop_after_stall(packet, reason);
            }
            bail!("{reason}");
        }
        self.stall_run_frames = 0;
        let start = if delta_us >= 0 {
            anchor
                .captured_start
                .checked_add(Duration::from_micros(delta_us as u64))
        } else {
            anchor
                .captured_start
                .checked_sub(Duration::from_micros((-delta_us) as u64))
        }
        .context("PCM capture timestamp overflow")?;
        let mut end = start
            .checked_add(Duration::from_secs_f64(packet.frames as f64 / 48000.0))
            .context("PCM capture timestamp overflow")?;
        if end > now + anchor.uncertainty + Duration::from_micros(25) {
            // An exact capture clock (AVFoundation, Pulse's own stamps) that
            // runs ahead of the host is broken. A DirectShow packet is mapped
            // through its smoothed stamp (`PulseTimeline`), and a
            // delivery-stamped filter's stamp says when its capture thread
            // ran, not when the audio was captured; the PCM in hand ended by
            // now. It ends now, and the worker keeps the microphone (#3214:
            // this stop silenced the field microphone for 7–9 s at a time).
            if anchor.stamp_jitter.is_zero() {
                bail!("PCM is ahead of its capture clock");
            }
            self.ahead.packets += 1;
            self.ahead.max = self.ahead.max.max(end.saturating_duration_since(now));
            end = now;
        }
        self.last_sequence = Some(packet.sequence);
        self.last_end_pts = Some(
            packet
                .pts
                .checked_add(packet.frames as i64)
                .context("PCM timestamp overflow")?,
        );
        let first = *self.first_pts.get_or_insert(packet.pts);
        Ok(Some((
            ((packet.pts - first) as u64) * 1_000_000 / 48000,
            end,
        )))
    }

    /// Drops a delivery-stamped packet the clock cannot vouch for after a
    /// capture stall, and keeps its sequence and count, so the next packet
    /// follows it and the bus reads the gap as lost audio. Past
    /// [`DSHOW_STALL_BURST_LIMIT_FRAMES`] in a row, `reason` stops the worker.
    fn drop_after_stall(
        &mut self,
        packet: PcmDescription,
        reason: String,
    ) -> Result<Option<(u64, Instant)>> {
        let run = self.stall_run_frames + packet.frames as u64;
        if run > DSHOW_STALL_BURST_LIMIT_FRAMES {
            bail!(
                "{reason}, after {} ms of PCM dropped past it",
                self.stall_run_frames * 1_000 / 48_000
            );
        }
        self.stall_run_frames = run;
        self.last_sequence = Some(packet.sequence);
        self.last_end_pts = Some(
            packet
                .pts
                .checked_add(packet.frames as i64)
                .context("PCM timestamp overflow")?,
        );
        Ok(None)
    }

    /// Takes a packet the timeline dropped to pull its count back
    /// ([`DSHOW_REALIGN_LIMIT_FRAMES`]): its sequence is used, and the count
    /// does not move, so the next packet starts where this one would have.
    fn skip_realigned(&mut self, packet: PcmDescription) -> Result<()> {
        if self
            .last_sequence
            .is_none_or(|last| packet.sequence != last + 1)
        {
            bail!("Capture PCM metadata sequence regressed or skipped an interval");
        }
        self.last_sequence = Some(packet.sequence);
        Ok(())
    }
}

use crate::audio::{AudioCaptureStats, AudioFrame};
use crate::process_job::{output_owned_std_with_timeout, spawn_owned_std};
use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;

type Failure = Arc<Mutex<Option<String>>>;

/// How much of the worker's stderr a readiness failure may carry (plan 195
/// S1): the last few diagnostic lines, never the PCM metadata stream.
const STDERR_TAIL_LINES: usize = 3;
const STDERR_TAIL_BYTES: usize = 300;
const STDERR_TAIL_LINE_BYTES: usize = 120;

/// The worker's last stderr lines, with the device name and its DirectShow
/// moniker redacted, so a failure reason in a support bundle says what FFmpeg
/// said (a device busy, a format it could not open, a dropped real-time
/// buffer) without naming the user's hardware.
#[derive(Debug, Default)]
pub(crate) struct WorkerStderrTail {
    lines: VecDeque<String>,
    redact: Vec<String>,
}

pub(crate) type StderrTail = Arc<Mutex<WorkerStderrTail>>;

impl WorkerStderrTail {
    pub(crate) fn new(mut redact: Vec<String>) -> Self {
        redact.retain(|needle| !needle.is_empty());
        // Longest first: a friendly name that is part of the moniker ("usb")
        // would break the moniker up, and leave the rest of it readable.
        redact.sort_by_key(|needle| std::cmp::Reverse(needle.len()));
        Self {
            lines: VecDeque::new(),
            redact,
        }
    }

    /// Keeps a diagnostic line; metadata records and blank lines are skipped.
    pub(crate) fn push(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() || !metadata_records(line).is_empty() {
            return;
        }
        let redacted = bounded_prefix(&self.redact(line), STDERR_TAIL_LINE_BYTES);
        self.lines.push_back(redacted);
        while self.lines.len() > STDERR_TAIL_LINES {
            self.lines.pop_front();
        }
    }

    /// `text` with the device name and its moniker replaced by `<device>`.
    fn redact(&self, text: &str) -> String {
        let mut redacted = text.to_string();
        for needle in &self.redact {
            redacted = redacted.replace(needle, "<device>");
        }
        redacted
    }

    /// `line | line | line`, at most `STDERR_TAIL_BYTES`, or `None` when the
    /// worker printed nothing but metadata.
    pub(crate) fn render(&self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let joined = self.lines.iter().cloned().collect::<Vec<_>>().join(" | ");
        Some(bounded_prefix(&joined, STDERR_TAIL_BYTES))
    }
}

/// How much of an assembler error, which can quote a whole stderr record, a
/// stop reason keeps once it is redacted.
const ASSEMBLER_REASON_BYTES: usize = 1024;

/// The first `max_bytes` of `text` on a char boundary, with an ellipsis when
/// anything was cut.
fn bounded_prefix(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes.saturating_sub(1);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

pub(crate) struct CapturedInput {
    pub device_name: String,
    pub receiver: mpsc::Receiver<AudioFrame>,
    pub stats: Arc<AudioCaptureStats>,
    pub owner: Box<dyn Send>,
    pub failure: Failure,
    /// Why the worker stopped, filled only by a cause that ends it (#3214
    /// review): a named clock refusal, a bounded queue overflow, a pipe
    /// failure, the assembler's own refusal. An FFmpeg stderr line that only
    /// mentions an error, while PCM keeps flowing, may lead `failure` but
    /// never fills this.
    pub stop_cause: Failure,
    pub stderr_tail: StderrTail,
}

struct Worker {
    child: Child,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.child.kill();
        // The enclosing producer owner retains its permit through this reap.
        // Session callers have a separate five-second cleanup receipt deadline;
        // an OS-level stuck reap remains quarantined with its exact owner.
        let _ = self.child.wait();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// `capture_command`'s argument list for each protocol, for the input-queue
/// golden (`recording::tests::ffmpeg_input_queue_snapshot_matches_the_golden`).
#[cfg(test)]
pub(crate) fn capture_command_snapshots() -> Vec<(String, Vec<String>)> {
    [
        ("avfoundation", CaptureProtocol::AvFoundation),
        ("directshow", CaptureProtocol::DirectShow),
        ("pulse", CaptureProtocol::Pulse),
    ]
    .into_iter()
    .map(|(name, protocol)| {
        let command = capture_command("ffmpeg", "lab-device", protocol);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        (name.to_string(), args)
    })
    .chain(plain::command_snapshots())
    .collect()
}

/// No console window, and above-normal priority for the DirectShow worker.
/// Windows gives a microphone's audio to threads inside the worker, and drops
/// it unreported when they run late. On the #3214 laptop, with the GPU at
/// 86 %, the worker lost 3.2 s of a 5 min take at normal priority, even with
/// 16 capture buffers, and nothing at this priority with the GPU at 91 %.
#[cfg(windows)]
fn capture_creation_flags(protocol: CaptureProtocol) -> u32 {
    use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
    match protocol {
        CaptureProtocol::DirectShow => (CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY_CLASS).0,
        _ => CREATE_NO_WINDOW.0,
    }
}

fn capture_command(ffmpeg: &str, device: &str, protocol: CaptureProtocol) -> Command {
    let mut command = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(capture_creation_flags(protocol));
    }
    command.env("TZ", "UTC0").args([
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "repeat+datetime+verbose",
        "-copyts",
    ]);
    command.args(crate::ffmpeg_input_queue::input_thread_queue_size("4"));
    command.args(["-probesize", "32", "-analyzeduration", "0"]);
    if protocol == CaptureProtocol::Pulse {
        command.envs(crate::linux_pulse_audio::pulse_pinned_source_env());
        // 10 ms fragments (480 stereo s16 frames): one bounded PCM record per
        // fragment. `-wallclock` is FFmpeg's default and spelled out because
        // the capture clock depends on it.
        command.args([
            "-f",
            "pulse",
            "-wallclock",
            "1",
            "-sample_rate",
            "48000",
            "-channels",
            "2",
            "-fragment_size",
            "1920",
            "-i",
            device,
        ]);
    } else if protocol == CaptureProtocol::DirectShow {
        command.args([
            "-f",
            "dshow",
            "-videorc_audio_clock",
            "1",
            "-audio_buffer_size",
            "20",
            // FFmpeg drops from 62 % full. That must hold all 16 capture
            // buffers of 20 ms that the worker asks for, up to 48 kHz float
            // stereo (123 KB), or a burst they saved is lost here.
            "-rtbufsize",
            "262144",
            "-i",
            &format!("audio={device}"),
        ]);
    } else {
        command.args([
            "-f",
            "avfoundation",
            "-videorc_audio_clock",
            "1",
            "-videorc_audio_uid",
            device,
            "-i",
            "none:none",
        ]);
    }
    command.args([
        "-map",
        "0:a:0",
        "-vn",
        "-af",
        "aresample=48000:async=0,aformat=sample_fmts=flt:channel_layouts=stereo,ashowinfo",
        "-c:a",
        "pcm_f32le",
        "-f",
        "f32le",
        "pipe:1",
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn resolve_target(ffmpeg: &str, id: &str) -> Result<(String, String)> {
    if id.starts_with("microphone:avfoundation:") {
        bail!(
            "This saved AVFoundation microphone uses an unbound device index. Select the microphone again to confirm its stable identity"
        );
    }
    if let Some(uid) = crate::devices::parse_avfoundation_microphone_uid(id) {
        if !cfg!(target_os = "macos") {
            bail!("AVFoundation microphones require macOS");
        }
        let help = output_owned_std_with_timeout(
            Command::new(ffmpeg).args(["-hide_banner", "-h", "demuxer=avfoundation"]),
            Duration::from_secs(1),
        )?;
        let help = String::from_utf8_lossy(&help.stdout);
        if !help.contains("-videorc_audio_clock")
            || !help.contains("Videorc AVF clock protocol 1)")
            || !help.contains("-videorc_audio_uid")
        {
            bail!("This FFmpeg build lacks the required AVFoundation capture clock protocol");
        }
        let output = output_owned_std_with_timeout(
            Command::new(ffmpeg).args([
                "-hide_banner",
                "-f",
                "avfoundation",
                "-list_devices",
                "true",
                "-i",
                "",
            ]),
            Duration::from_secs(2),
        )?;
        let devices =
            crate::devices::parse_avfoundation_devices(&String::from_utf8_lossy(&output.stderr));
        let matching: Vec<_> = devices
            .iter()
            .filter(|device| {
                device.kind == crate::devices::AvFoundationDeviceKind::Audio
                    && device.uid_hex.as_deref() == Some(uid)
            })
            .collect();
        if matching.len() != 1 {
            bail!("The selected AVFoundation microphone is missing or ambiguous");
        }
        return Ok((uid.to_string(), matching[0].name.clone()));
    }
    if let Some(name) = crate::audio::parse_windows_dshow_microphone_id(id) {
        if !cfg!(target_os = "windows") {
            bail!("DirectShow microphones require Windows");
        }
        if name.is_empty() || name.contains(['\0', '\r', '\n']) {
            bail!("Invalid DirectShow device identity");
        }
        ensure_dshow_protocol(ffmpeg)?;
        let target = resolve_with_inventory_cache(
            dshow_inventory_cache(),
            std::path::Path::new(ffmpeg),
            Instant::now(),
            |inventory| resolve_dshow_name(inventory, &name),
            || fetch_dshow_inventory(ffmpeg),
        )?;
        return Ok((target, name));
    }
    if let Some(source) = crate::linux_pulse_audio::parse_linux_pulse_microphone_id(id) {
        if !cfg!(target_os = "linux") {
            bail!("PulseAudio microphones require Linux");
        }
        if source.starts_with('-') || source.contains(['\0', '\r', '\n']) {
            bail!("Invalid PulseAudio source identity");
        }
        // Retest 154 (C4): an unplugged source is not opened at all, so the
        // session records silence and says so instead of another mic.
        #[cfg(target_os = "linux")]
        let listing = crate::linux_pulse_audio::linux_pulse_sources_blocking(ffmpeg);
        #[cfg(not(target_os = "linux"))]
        let listing: Option<Vec<crate::linux_pulse_audio::PulseSource>> = None;
        ensure_pulse_source_present(listing.as_deref(), &source)?;
        return Ok((source.clone(), source));
    }
    bail!("This microphone capture adapter does not recognize the device identity")
}

fn ensure_pulse_source_present(
    listing: Option<&[crate::linux_pulse_audio::PulseSource]>,
    source: &str,
) -> Result<()> {
    if crate::linux_pulse_audio::pulse_source_missing(listing, source) {
        return Err(WorkerStartError::new(
            WorkerStartFailureKind::DeviceNotInInventory,
            crate::linux_pulse_audio::pulse_source_not_connected_message(source),
        )
        .into());
    }
    Ok(())
}

/// Limits for the worker's two probe children. A cold `ffmpeg-capture.exe`
/// under antivirus scanning, or a DirectShow enumeration that walks virtual
/// devices and capture cards, took longer than the old 1 s / 2 s on a
/// tester's Iris Xe laptop and cost the whole session its microphone.
const DSHOW_PROTOCOL_PROBE_LIMIT: Duration = Duration::from_secs(4);
const DSHOW_INVENTORY_PROBE_LIMIT: Duration = Duration::from_secs(8);
/// A cached inventory older than this is refreshed before use, so a device
/// that was replaced (new moniker, same name) is not resolved stale forever.
const DSHOW_INVENTORY_TTL: Duration = Duration::from_secs(10 * 60);

fn probe_command(worker: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(worker);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW, like the capture command itself.
        command.creation_flags(0x0800_0000);
    }
    command
}

/// Workers whose protocol probe passed, keyed by path, size and mtime so a
/// replaced binary is checked again. Failures are never cached.
fn verified_workers() -> &'static Mutex<std::collections::HashSet<WorkerIdentity>> {
    static VERIFIED: std::sync::OnceLock<Mutex<std::collections::HashSet<WorkerIdentity>>> =
        std::sync::OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WorkerIdentity {
    path: std::path::PathBuf,
    len: Option<u64>,
    modified: Option<SystemTime>,
}

impl WorkerIdentity {
    fn of(worker: &str) -> Self {
        let metadata = std::fs::metadata(worker).ok();
        Self {
            path: std::path::PathBuf::from(worker),
            len: metadata.as_ref().map(std::fs::Metadata::len),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
        }
    }
}

fn ensure_dshow_protocol(worker: &str) -> Result<()> {
    let identity = WorkerIdentity::of(worker);
    if verified_workers()
        .lock()
        .map(|verified| verified.contains(&identity))
        .unwrap_or(false)
    {
        return Ok(());
    }
    let help = output_owned_std_with_timeout(
        probe_command(worker).args(["-hide_banner", "-h", "demuxer=dshow"]),
        DSHOW_PROTOCOL_PROBE_LIMIT,
    )
    .map_err(|error| probe_error("protocol", error))?;
    let help = String::from_utf8_lossy(&help.stdout);
    if !help.contains("-videorc_audio_clock") || !help.contains("Videorc DShow clock protocol 1)") {
        return Err(WorkerStartError::new(
            WorkerStartFailureKind::ProtocolMissing,
            "The capture worker lacks DirectShow clock protocol 1",
        )
        .into());
    }
    if let Ok(mut verified) = verified_workers().lock() {
        verified.insert(identity);
    }
    Ok(())
}

fn fetch_dshow_inventory(worker: &str) -> Result<String> {
    let output = output_owned_std_with_timeout(
        probe_command(worker).args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ]),
        DSHOW_INVENTORY_PROBE_LIMIT,
    )
    .map_err(|error| probe_error("device inventory", error))?;
    Ok(String::from_utf8_lossy(&output.stderr).into_owned())
}

/// The last DirectShow inventory the worker printed. Held while it is
/// refreshed, so a session start waits for an in-flight warm-up instead of
/// running a second enumeration beside it.
#[derive(Debug, Clone)]
pub(crate) struct CachedDshowInventory {
    worker: std::path::PathBuf,
    fetched_at: Instant,
    text: String,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    microphone_names: Option<Vec<String>>,
}

pub(crate) type DshowInventoryCache = Mutex<Option<CachedDshowInventory>>;

fn dshow_inventory_cache() -> &'static DshowInventoryCache {
    static CACHE: std::sync::OnceLock<DshowInventoryCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Resolves against the cached inventory, refreshing it when it is missing,
/// stale, from another worker, or lacks the device (a newly connected mic).
/// At most one refresh per call.
fn resolve_with_inventory_cache(
    cache: &DshowInventoryCache,
    worker: &std::path::Path,
    now: Instant,
    mut resolve: impl FnMut(&str) -> Result<String>,
    refresh: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let mut cached = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = cached.as_ref()
        && entry.worker == worker
        && now.saturating_duration_since(entry.fetched_at) < DSHOW_INVENTORY_TTL
    {
        match resolve(&entry.text) {
            Ok(target) => {
                tracing::debug!("Capture worker resolved its device from the cached inventory");
                return Ok(target);
            }
            Err(error)
                if worker_start_failure_kind(&error)
                    != Some(WorkerStartFailureKind::DeviceNotInInventory) =>
            {
                return Err(error);
            }
            Err(_) => {}
        }
    }
    let text = refresh()?;
    let target = resolve(&text);
    *cached = Some(CachedDshowInventory {
        worker: worker.to_path_buf(),
        fetched_at: now,
        text,
        microphone_names: None,
    });
    target
}

/// Refreshes the cached inventory off the start path when the microphone set
/// that discovery reports changed, or the cache is stale. Discovery calls it
/// after every Windows device listing; one warm-up runs at a time.
#[cfg(target_os = "windows")]
pub(crate) fn warm_dshow_inventory(output_ffmpeg: &str, microphone_names: Vec<String>) {
    static WARMING: AtomicBool = AtomicBool::new(false);
    let worker = windows_worker_path(output_ffmpeg);
    if !worker.is_file() || WARMING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = thread::Builder::new()
        .name("dshow-inventory-warm".into())
        .spawn(move || {
            let worker_text = worker.to_string_lossy().into_owned();
            let _ = warm_inventory_cache(
                dshow_inventory_cache(),
                &worker,
                microphone_names,
                Instant::now(),
                || {
                    ensure_dshow_protocol(&worker_text)?;
                    fetch_dshow_inventory(&worker_text)
                },
            );
            WARMING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        WARMING.store(false, Ordering::Release);
    }
}

/// Returns whether a refresh ran.
#[cfg(any(test, target_os = "windows"))]
fn warm_inventory_cache(
    cache: &DshowInventoryCache,
    worker: &std::path::Path,
    microphone_names: Vec<String>,
    now: Instant,
    refresh: impl FnOnce() -> Result<String>,
) -> Result<bool> {
    let mut microphone_names = microphone_names;
    microphone_names.sort();
    let mut cached = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let current = cached.as_ref().is_some_and(|entry| {
        entry.worker == worker
            && now.saturating_duration_since(entry.fetched_at) < DSHOW_INVENTORY_TTL
            && entry.microphone_names.as_ref() == Some(&microphone_names)
    });
    if current {
        return Ok(false);
    }
    match refresh() {
        Ok(text) => {
            *cached = Some(CachedDshowInventory {
                worker: worker.to_path_buf(),
                fetched_at: now,
                text,
                microphone_names: Some(microphone_names),
            });
            Ok(true)
        }
        Err(error) => {
            tracing::warn!("Capture worker inventory warm-up failed: {error:#}");
            Err(error)
        }
    }
}

pub(crate) fn windows_worker_path(output_ffmpeg: &str) -> std::path::PathBuf {
    std::path::Path::new(output_ffmpeg).with_file_name("ffmpeg-capture.exe")
}

fn resolve_dshow_name(inventory: &str, selected: &str) -> Result<String> {
    resolve_dshow_kind(inventory, selected, "(audio)")
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn resolve_dshow_video_name(inventory: &str, selected: &str) -> Result<String> {
    let identity = crate::camera_capture::WindowsDshowCameraIdentity {
        friendly_name: selected.to_string(),
        instance_hash: None,
    };
    resolve_dshow_video_identity(inventory, &identity)
}

/// Resolves a parsed Windows DirectShow camera identity against FFmpeg's
/// `-list_devices true -f dshow -i dummy` stderr output (plan 279 M1).
///
/// - Twin ids (`instance_hash == Some(...)`) match only by the `@device_pnp_...`
///   moniker's normalized PnP device instance path hash, never by friendly name.
/// - Legacy hex-of-name ids (`instance_hash == None`) match by friendly name
///   only when unique; when two or more cameras share the name, resolution
///   refuses with a plain reason instead of guessing.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn resolve_dshow_video_identity(
    inventory: &str,
    identity: &crate::camera_capture::WindowsDshowCameraIdentity,
) -> Result<String> {
    let devices = parse_dshow_inventory(inventory, "(video)");
    if let Some(wanted_hash) = identity.instance_hash.as_deref() {
        let mut matched_devices: Vec<&str> = Vec::new();
        for (_, alternates) in &devices {
            let matching_moniker = alternates.iter().find(|alternate| {
                alternate
                    .get(..12)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("@device_pnp_"))
                    && crate::camera_capture::windows_pnp_device_instance_path(alternate)
                        .map(|inst| crate::camera_capture::windows_pnp_instance_hash(&inst))
                        .as_deref()
                        == Some(wanted_hash)
            });
            if let Some(moniker) = matching_moniker {
                matched_devices.push(moniker.as_str());
            }
        }
        if matched_devices.is_empty() {
            let same_name_present = devices
                .iter()
                .any(|(name, _)| name == &identity.friendly_name);
            let reason = if same_name_present {
                format!(
                    "Could not find `{}` on its saved USB port. Plug it back into the port it used, or choose it again in Sources.",
                    identity.friendly_name
                )
            } else {
                format!(
                    "`{}` isn't connected. Plug it back into the port it used, or choose another camera in Sources.",
                    identity.friendly_name
                )
            };
            return Err(WorkerStartError::new(
                WorkerStartFailureKind::DeviceNotInInventory,
                reason,
            )
            .into());
        }
        if matched_devices.len() > 1 {
            return Err(WorkerStartError::new(
                WorkerStartFailureKind::DeviceNotInInventory,
                format!(
                    "More than one `{}` matched the same USB port, so Videorc can't tell them apart. Plug it back into the port it used, or choose it again in Sources.",
                    identity.friendly_name
                ),
            )
            .into());
        }
        return validate_dshow_moniker(&devices, matched_devices[0]);
    }

    let matching: Vec<_> = devices
        .iter()
        .filter(|(name, _)| name == &identity.friendly_name)
        .collect();
    if matching.is_empty() {
        return Err(WorkerStartError::new(
            WorkerStartFailureKind::DeviceNotInInventory,
            "The selected DirectShow device is missing or its friendly name is ambiguous",
        )
        .into());
    }
    if matching.len() > 1 {
        return Err(WorkerStartError::new(
            WorkerStartFailureKind::DeviceNotInInventory,
            format!(
                "More than one `{}` is connected, so Videorc can't tell which one this scene used. Plug it back into the port it used, or choose it again in Sources.",
                identity.friendly_name
            ),
        )
        .into());
    }
    let target = preferred_dshow_moniker(&matching[0].1).unwrap_or(&identity.friendly_name);
    validate_dshow_moniker(&devices, target)
}

fn parse_dshow_inventory(inventory: &str, kind: &str) -> Vec<(String, Vec<String>)> {
    // Every alternative name a device lists, in FFmpeg's order. One device can
    // list several: a USB camera behind the Windows Camera Frame Server has its
    // own `@device_pnp_` moniker and a `@device_sw_` proxy after it.
    let mut devices: Vec<(String, Vec<String>)> = Vec::new();
    let mut current = false;
    for line in inventory.lines() {
        if line.contains("Alternative name") {
            if current
                && let Some((_, alternates)) = devices.last_mut()
                && let Some(alternate) = quoted_name(line)
            {
                alternates.push(alternate);
            }
        } else if line.contains("(audio)") || line.contains("(video)") {
            current = line.contains(kind);
            if current && let Some(name) = quoted_name(line) {
                devices.push((name, Vec::new()));
            }
        }
    }
    devices
}

fn validate_dshow_moniker(devices: &[(String, Vec<String>)], target: &str) -> Result<String> {
    if target.is_empty()
        || target.contains(['\0', '\r', '\n', ':', '='])
        || devices
            .iter()
            .filter(|(_, alternates)| alternates.iter().any(|alternate| alternate == target))
            .count()
            > 1
    {
        bail!("The selected DirectShow alternative name is ambiguous");
    }
    Ok(target.into())
}

fn resolve_dshow_kind(inventory: &str, selected: &str, kind: &str) -> Result<String> {
    let devices = parse_dshow_inventory(inventory, kind);
    let matching: Vec<_> = devices
        .iter()
        .filter(|(name, _)| name == selected)
        .collect();
    if matching.len() != 1 {
        return Err(WorkerStartError::new(
            WorkerStartFailureKind::DeviceNotInInventory,
            "The selected DirectShow device is missing or its friendly name is ambiguous",
        )
        .into());
    }
    let target = preferred_dshow_moniker(&matching[0].1).unwrap_or(selected);
    validate_dshow_moniker(&devices, target)
}

/// The moniker to open a device by: its own `@device_pnp_` interface when it
/// lists one, else the first it lists. A `@device_sw_` Frame Server proxy
/// listed after the PnP moniker can fail to open with an I/O error while the
/// device itself works; the last-listed name used to win.
fn preferred_dshow_moniker(alternates: &[String]) -> Option<&str> {
    alternates
        .iter()
        .find(|alternate| alternate.starts_with("@device_pnp_"))
        .or_else(|| alternates.first())
        .map(String::as_str)
}
fn quoted_name(line: &str) -> Option<String> {
    let first = line.find('"')?;
    let last = line.rfind('"')?;
    (last > first).then(|| line[first + 1..last].to_string())
}

#[cfg(target_os = "macos")]
mod host_clock {
    #[repr(C)]
    pub struct Timebase {
        pub numer: u32,
        pub denom: u32,
    }
    unsafe extern "C" {
        pub fn mach_timebase_info(info: *mut Timebase) -> i32;
        pub fn mach_absolute_time() -> u64;
    }
}

impl ClockPair {
    fn sample() -> Result<Self> {
        for _ in 0..3 {
            let before = Instant::now();
            let wall_ns = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as i128;
            #[cfg(target_os = "macos")]
            let host_ns = {
                let mut scale = host_clock::Timebase { numer: 0, denom: 0 };
                let result = unsafe { host_clock::mach_timebase_info(&mut scale) };
                if result != 0 || scale.denom == 0 {
                    bail!("The macOS capture host clock is unavailable");
                }
                Some(u64::try_from(
                    u128::from(unsafe { host_clock::mach_absolute_time() })
                        * u128::from(scale.numer)
                        / u128::from(scale.denom),
                )?)
            };
            #[cfg(not(target_os = "macos"))]
            let host_ns = None;
            let after = Instant::now();
            let uncertainty = after.duration_since(before);
            if uncertainty <= Duration::from_millis(1) {
                return Ok(Self {
                    monotonic: before + uncertainty / 2,
                    host_ns,
                    wall_ns,
                    uncertainty,
                });
            }
        }
        bail!("The capture clock mapping could not meet its one-millisecond uncertainty budget")
    }
}

/// What a worker stderr line says about why the worker is stopping, if
/// anything. A named capture-clock refusal comes first: the patched worker
/// prints it just before FFmpeg's generic "Error during demuxing" line, and
/// the first failure recorded is the one the session reports. Left to the
/// metadata thread (which polls every 10 ms) the generic line won that race
/// on the field Intel SST microphone, and the check that killed the capture
/// went unnamed.
fn stderr_line_failure(text: &str) -> Option<String> {
    if text.contains("VIDEORC_DSHOW_CLOCK_INVALID") {
        return Some(format!(
            "DirectShow could not map the selected device capture clock{}",
            dshow_invalid_detail(text)
        ));
    }
    if text.contains("VIDEORC_AVF_CLOCK_INVALID") {
        return Some(
            "AVFoundation could not convert the selected device capture clock".to_string(),
        );
    }
    if text.contains("Error")
        || text.contains("error")
        || text.contains("denied")
        || text.contains("Could not")
    {
        return Some(text.chars().take(512).collect());
    }
    None
}

/// `try_send` refused the bytes. Nothing was queued: PCM stays aligned with
/// the metadata that describes it.
#[derive(Debug, PartialEq, Eq)]
enum RawPcmSendError {
    /// `buf.len() + bytes.len()` would pass [`RAW_PCM_QUEUE_MAX_BYTES`].
    Full,
    /// The assembler dropped its receiver.
    Disconnected,
}

struct RawPcmState {
    buf: VecDeque<u8>,
    senders: usize,
    receivers: usize,
}

struct RawPcmShared {
    state: Mutex<RawPcmState>,
    readable: Condvar,
}

struct RawPcmSender {
    shared: Arc<RawPcmShared>,
}

struct RawPcmReceiver {
    shared: Arc<RawPcmShared>,
}

fn raw_pcm_queue() -> (RawPcmSender, RawPcmReceiver) {
    let shared = Arc::new(RawPcmShared {
        state: Mutex::new(RawPcmState {
            buf: VecDeque::new(),
            senders: 1,
            receivers: 1,
        }),
        readable: Condvar::new(),
    });
    (
        RawPcmSender {
            shared: Arc::clone(&shared),
        },
        RawPcmReceiver { shared },
    )
}

fn take_pcm_bytes(state: &mut RawPcmState) -> Option<Vec<u8>> {
    if state.buf.is_empty() {
        None
    } else {
        Some(state.buf.drain(..).collect())
    }
}

impl RawPcmSender {
    /// Copies `bytes` onto the queue, or leaves the queue untouched.
    fn try_send(&self, bytes: &[u8]) -> Result<(), RawPcmSendError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.receivers == 0 {
            return Err(RawPcmSendError::Disconnected);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        if state.buf.len().saturating_add(bytes.len()) > RAW_PCM_QUEUE_MAX_BYTES {
            return Err(RawPcmSendError::Full);
        }
        state.buf.extend(bytes.iter().copied());
        drop(state);
        self.shared.readable.notify_one();
        Ok(())
    }
}

impl Drop for RawPcmSender {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.senders = state.senders.saturating_sub(1);
        let closed = state.senders == 0;
        drop(state);
        if closed {
            self.shared.readable.notify_all();
        }
    }
}

impl RawPcmReceiver {
    fn recv_timeout(&self, timeout: Duration) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(bytes) = take_pcm_bytes(&mut state) {
                return Ok(bytes);
            }
            if state.senders == 0 {
                return Err(mpsc::RecvTimeoutError::Disconnected);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            let (guard, waited) = self
                .shared
                .readable
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
            if waited.timed_out() {
                if let Some(bytes) = take_pcm_bytes(&mut state) {
                    return Ok(bytes);
                }
                if state.senders == 0 {
                    return Err(mpsc::RecvTimeoutError::Disconnected);
                }
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
        }
    }

    fn try_recv(&self) -> Result<Vec<u8>, mpsc::TryRecvError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(bytes) = take_pcm_bytes(&mut state) {
            Ok(bytes)
        } else if state.senders == 0 {
            Err(mpsc::TryRecvError::Disconnected)
        } else {
            Err(mpsc::TryRecvError::Empty)
        }
    }
}

impl Drop for RawPcmReceiver {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.receivers = state.receivers.saturating_sub(1);
    }
}

fn fail(failure: &Failure, message: impl Into<String>) {
    let mut slot = failure.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        let message = message.into();
        tracing::warn!(reason = %message, "Capture worker stopped");
        *slot = Some(message);
    }
}

/// A cause that ends the worker: the first one is its stop cause, and leads
/// `failure` when nothing came before it.
fn fail_terminal(failure: &Failure, stop_cause: &Failure, message: impl Into<String>) {
    let message = message.into();
    fail(failure, message.clone());
    let mut slot = stop_cause.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        *slot = Some(message);
    }
}

/// Records what a worker stderr line says about a stop, with the device name
/// and its moniker redacted as in the tail (#3214 review: the reason reaches
/// the session log). Only a named clock refusal, which the worker prints as
/// it stops, is a stop cause; any other line that mentions an error may be
/// followed by more PCM, so it only fills `failure`.
fn record_stderr_failure(text: &str, tail: &StderrTail, failure: &Failure, stop_cause: &Failure) {
    // Redacted before the reason is cut to length: a name the cut split would
    // no longer match.
    let text = &tail.lock().unwrap_or_else(|p| p.into_inner()).redact(text);
    let Some(reason) = stderr_line_failure(text) else {
        return;
    };
    if text.contains("VIDEORC_DSHOW_CLOCK_INVALID") || text.contains("VIDEORC_AVF_CLOCK_INVALID") {
        fail_terminal(failure, stop_cause, reason);
    } else {
        fail(failure, reason);
    }
}

/// Takes one worker stderr line; `false` ends the reader. What the line says
/// about a stop is recorded before its records reach the assembler, which
/// refuses the same clock record without knowing the device's name.
fn relay_stderr_line(
    text: &str,
    metadata: &mpsc::SyncSender<String>,
    tail: &StderrTail,
    failure: &Failure,
    stop_cause: &Failure,
) -> bool {
    tail.lock().unwrap_or_else(|p| p.into_inner()).push(text);
    record_stderr_failure(text, tail, failure, stop_cause);
    for record in metadata_records(text) {
        match metadata.try_send(record) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                fail_terminal(
                    failure,
                    stop_cause,
                    "Capture timestamp metadata exceeded its bounded queue",
                );
                return false;
            }
            // The assembler is gone. Do not record that as an overflow.
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
        }
    }
    true
}

/// Records why the assembler stopped. Its error can quote a stderr record, so
/// it is redacted like one, and cut to length only then.
fn record_assembler_failure(
    error: &anyhow::Error,
    tail: &StderrTail,
    failure: &Failure,
    stop_cause: &Failure,
) {
    let reason = tail
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .redact(&error.to_string());
    fail_terminal(
        failure,
        stop_cause,
        bounded_prefix(&reason, ASSEMBLER_REASON_BYTES),
    );
}

pub(crate) fn open(ffmpeg: &str, device_id: &str) -> Result<CapturedInput> {
    let protocol = if crate::audio::parse_windows_dshow_microphone_id(device_id).is_some() {
        CaptureProtocol::DirectShow
    } else if crate::linux_pulse_audio::parse_linux_pulse_microphone_id(device_id).is_some() {
        CaptureProtocol::Pulse
    } else {
        CaptureProtocol::AvFoundation
    };
    let worker = if protocol == CaptureProtocol::DirectShow {
        windows_worker_path(ffmpeg).to_string_lossy().into_owned()
    } else {
        ffmpeg.into()
    };
    let (device, device_name) = resolve_target(&worker, device_id)?;
    let clock_pair = ClockPair::sample()?;
    tracing::debug!(
        uncertainty_us = clock_pair.uncertainty.as_micros(),
        "Mapped capture worker clock"
    );
    let child = spawn_owned_std(&mut capture_command(&worker, &device, protocol))?;
    let stop = Arc::new(AtomicBool::new(false));
    let failure: Failure = Arc::new(Mutex::new(None));
    let stop_cause: Failure = Arc::new(Mutex::new(None));
    let stderr_tail: StderrTail = Arc::new(Mutex::new(WorkerStderrTail::new(vec![
        device_name.clone(),
        device.clone(),
    ])));
    let stats = Arc::new(AudioCaptureStats::default());
    let mut owner = Worker {
        child,
        stop: stop.clone(),
        threads: Vec::new(),
    };
    let stdout = owner
        .child
        .stdout
        .take()
        .context("Capture PCM pipe is unavailable")?;
    let stderr = owner
        .child
        .stderr
        .take()
        .context("Capture metadata pipe is unavailable")?;
    let (raw_tx, raw_rx) = raw_pcm_queue();
    // 10.24 s of single-record 10 ms Pulse packets, or more than 5.1 s when a
    // packet is a clock line plus ashowinfo. See `METADATA_QUEUE_RECORDS`.
    let (metadata_tx, metadata_rx) = mpsc::sync_channel::<String>(METADATA_QUEUE_RECORDS);
    // 16 packets is 160 ms of 10 ms frames, matching `SYSTEM_AUDIO_PLAYOUT_DELAY`.
    // Delivery stays `try_send`: a full queue drops one packet and never blocks.
    let (pcm_tx, receiver) = mpsc::sync_channel::<AudioFrame>(16);
    let read_stop = stop.clone();
    let read_failure = failure.clone();
    let read_stop_cause = stop_cause.clone();
    owner.threads.push(
        thread::Builder::new()
            .name("capture-pcm-read".into())
            .spawn(move || {
                // The worker blocks on its pipes once these threads run late.
                #[cfg(windows)]
                let _mmcss = crate::windows_mmcss::MmcssTask::join();
                let mut stdout = stdout;
                let mut bytes = [0u8; 8192];
                while !read_stop.load(Ordering::Acquire) {
                    match stdout.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(count) => match raw_tx.try_send(&bytes[..count]) {
                            Ok(()) => {}
                            Err(RawPcmSendError::Full) => {
                                fail_terminal(
                                    &read_failure,
                                    &read_stop_cause,
                                    "Capture PCM exceeded its bounded queue",
                                );
                                break;
                            }
                            // The assembler is gone. Do not record that as an overflow.
                            Err(RawPcmSendError::Disconnected) => break,
                        },
                        Err(error) => {
                            fail_terminal(
                                &read_failure,
                                &read_stop_cause,
                                format!("Capture PCM read failed: {error}"),
                            );
                            break;
                        }
                    }
                }
            })?,
    );
    let read_stop = stop.clone();
    let read_failure = failure.clone();
    let read_stop_cause = stop_cause.clone();
    let read_tail = stderr_tail.clone();
    owner.threads.push(
        thread::Builder::new()
            .name("capture-clock-read".into())
            .spawn(move || {
                #[cfg(windows)]
                let _mmcss = crate::windows_mmcss::MmcssTask::join();
                let mut stderr = BufReader::new(stderr);
                let mut bytes = [0u8; 1024];
                let mut line = Vec::new();
                while !read_stop.load(Ordering::Acquire) {
                    let count = match stderr.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(count) => count,
                        Err(_) => break,
                    };
                    for byte in &bytes[..count] {
                        if *byte == b'\n' || *byte == b'\r' {
                            let text = String::from_utf8_lossy(&line).into_owned();
                            line.clear();
                            if !relay_stderr_line(
                                &text,
                                &metadata_tx,
                                &read_tail,
                                &read_failure,
                                &read_stop_cause,
                            ) {
                                return;
                            }
                        } else {
                            line.push(*byte);
                            if line.len() > MAX_METADATA_BYTES {
                                fail_terminal(
                                    &read_failure,
                                    &read_stop_cause,
                                    "Capture worker emitted oversized timestamp metadata",
                                );
                                return;
                            }
                        }
                    }
                }
            })?,
    );
    let assemble_stop = stop.clone();
    let assemble_failure = failure.clone();
    let assemble_stop_cause = stop_cause.clone();
    let assemble_tail = stderr_tail.clone();
    let assemble_stats = stats.clone();
    owner.threads.push(
        thread::Builder::new()
            .name("capture-clock-pcm".into())
            .spawn(move || {
                #[cfg(windows)]
                let _mmcss = crate::windows_mmcss::MmcssTask::join();
                // The session reads a closed queue as the stop and the
                // failure slot as its reason: the queue stays open until the
                // reason is recorded.
                let keep_open = pcm_tx.clone();
                let result = assemble_pcm(
                    protocol,
                    clock_pair,
                    metadata_rx,
                    raw_rx,
                    pcm_tx,
                    &assemble_stop,
                    &assemble_stats,
                );
                if let Err(error) = result
                    && !assemble_stop.load(Ordering::Acquire)
                {
                    record_assembler_failure(
                        &error,
                        &assemble_tail,
                        &assemble_failure,
                        &assemble_stop_cause,
                    );
                }
                assemble_stop.store(true, Ordering::Release);
                drop(keep_open);
            })?,
    );
    Ok(CapturedInput {
        device_name,
        receiver,
        stats,
        owner: Box::new(owner),
        failure,
        stop_cause,
        stderr_tail,
    })
}

/// Cumulative interval evidence; logs contain no audio, device name, or path.
#[derive(Default)]
struct CaptureDiagnostics {
    packets: u64,
    input_frames: u64,
    input_rate: u64,
    native_overwritten: Option<u64>,
    last_input_end_us: Option<i64>,
    input_gap_us: u64,
    max_input_gap_us: u64,
    pcm_frames: u64,
    pcm_gap_frames: u64,
    max_pcm_gap_frames: u64,
    /// Frames the worker dropped, by cause: older than `max_capture_age`,
    /// refused by a full queue to the session bus, or a burst past the clock's
    /// stall allowance ([`DSHOW_STALL_BURST_LIMIT_FRAMES`]). The bus counts
    /// them all as one producer loss, so only this line tells them apart.
    stale_dropped_frames: u64,
    queue_full_dropped_frames: u64,
    after_stall_dropped_frames: u64,
    /// Frames the timeline dropped to pull a delivery-stamped count back to
    /// its stamps ([`DSHOW_REALIGN_LIMIT_FRAMES`]).
    realign_dropped_frames: u64,
    /// Packets FFmpeg's DirectShow callback refused inside the worker, its
    /// real-time buffer full ([`WORKER_RTBUFFER_DROP`]). They never reach
    /// the PCM count except as the gap they leave.
    worker_rtbuffer_dropped_packets: u64,
    last_drop_logged: Option<Instant>,
    /// A packet reached the queue since the last drop line.
    delivered_since_drop_logged: bool,
}
/// Why the worker dropped a packet it had assembled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureDrop {
    Stale,
    QueueFull,
    /// A delivery-stamped burst past the stall allowance; it carries no age.
    AfterStall,
    /// A delivery-stamped packet dropped to pull the count back to its
    /// stamps; it carries no age.
    Realign,
}
impl CaptureDrop {
    fn label(self) -> &'static str {
        match self {
            Self::Stale => "stale",
            Self::QueueFull => "queue-full",
            Self::AfterStall => "after-stall",
            Self::Realign => "realign",
        }
    }
}
impl CaptureDiagnostics {
    /// Counts a dropped packet and logs it, at most once a second; the
    /// interval line carries the totals. Info, not a warning: a microphone
    /// that stays open between sessions fills its queue while the next
    /// session starts, before the bus reads it (laptop run 11: 0.3 to 0.9 s
    /// at each start, none of it in a take). A take that loses audio says so
    /// in the bus and microphone end-of-capture lines.
    ///
    /// A queue-full drop is logged again only once a packet has got through
    /// since the last line. The idle meter holds a worker whose queue nothing
    /// reads for as long as Studio is open with a microphone; that logged
    /// once a second, all hour. Its drops are still counted, and the interval
    /// line carries the totals.
    fn dropped(&mut self, cause: CaptureDrop, frames: u64, age: Duration, now: Instant) {
        match cause {
            CaptureDrop::Stale => self.stale_dropped_frames += frames,
            CaptureDrop::QueueFull => self.queue_full_dropped_frames += frames,
            CaptureDrop::AfterStall => self.after_stall_dropped_frames += frames,
            CaptureDrop::Realign => self.realign_dropped_frames += frames,
        }
        if self
            .last_drop_logged
            .is_some_and(|logged| now.saturating_duration_since(logged) < Duration::from_secs(1))
        {
            return;
        }
        if cause == CaptureDrop::QueueFull
            && self.last_drop_logged.is_some()
            && !self.delivered_since_drop_logged
        {
            return;
        }
        self.last_drop_logged = Some(now);
        self.delivered_since_drop_logged = false;
        tracing::info!(
            cause = cause.label(),
            frames,
            age_ms = age.as_millis() as u64,
            stale_dropped_frames = self.stale_dropped_frames,
            queue_full_dropped_frames = self.queue_full_dropped_frames,
            after_stall_dropped_frames = self.after_stall_dropped_frames,
            realign_dropped_frames = self.realign_dropped_frames,
            "Capture worker dropped a packet"
        );
    }
    /// Counts a [`WORKER_RTBUFFER_DROP`] record; `false` for any other.
    fn worker_note(&mut self, record: &str) -> bool {
        let dropped = record == WORKER_RTBUFFER_DROP;
        self.worker_rtbuffer_dropped_packets += u64::from(dropped);
        dropped
    }
    /// A packet reached the queue to the session bus.
    fn delivered(&mut self) {
        self.delivered_since_drop_logged = true;
    }
    fn input(&mut self, line: &str, anchor: CaptureAnchor) -> Result<()> {
        let frames = u64::try_from(integer(line, "frames=")?)?;
        let rate = u64::try_from(integer(line, "rate=")?)?;
        if let Some(end) = self.last_input_end_us {
            // Microsecond export rounds sub-sample intervals; ignore <=1us.
            let gap = anchor.pts_us.saturating_sub(end).max(0) as u64;
            if gap > 1 {
                self.input_gap_us += gap;
                self.max_input_gap_us = self.max_input_gap_us.max(gap);
            }
        }
        self.last_input_end_us = Some(anchor.pts_us + (frames * 1_000_000 / rate) as i64);
        self.packets += 1;
        self.input_frames += frames;
        self.input_rate = rate;
        // Older protocol-v1 binaries predate this optional diagnostic field.
        if word_after(line, "overwritten=").is_ok() {
            self.native_overwritten = Some(u64::try_from(integer(line, "overwritten=")?)?);
        }
        Ok(())
    }
    fn pcm(&mut self, packet: PcmDescription, previous_end: Option<i64>) {
        self.pcm_frames += packet.frames as u64;
        if let Some(end) = previous_end {
            let gap = packet.pts.saturating_sub(end).max(0) as u64;
            self.pcm_gap_frames += gap;
            self.max_pcm_gap_frames = self.max_pcm_gap_frames.max(gap);
        }
    }
}

/// Where `assemble_pcm` reads time and waits for PCM. The host clock in the
/// app; a test drives it so a packet's PCM lands at an exact age instead of
/// racing the runner's scheduler against the match budget.
trait CaptureTime {
    fn now(&self) -> Instant;
    /// A monotonic instant and the wall clock (ns) read at it, for
    /// `observe_wall`.
    fn wall_now(&self) -> Option<(Instant, i128)>;
    /// Waits up to `poll` for the next PCM bytes.
    fn recv_pcm(
        &self,
        raw: &RawPcmReceiver,
        poll: Duration,
    ) -> Result<Vec<u8>, mpsc::RecvTimeoutError>;
    /// PCM bytes already queued, if any, without waiting.
    fn try_recv_pcm(&self, raw: &RawPcmReceiver) -> Result<Vec<u8>, mpsc::TryRecvError>;
}

struct HostTime;

impl CaptureTime for HostTime {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn wall_now(&self) -> Option<(Instant, i128)> {
        ClockPair::sample_wall_now()
    }
    fn recv_pcm(
        &self,
        raw: &RawPcmReceiver,
        poll: Duration,
    ) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
        raw.recv_timeout(poll)
    }
    fn try_recv_pcm(&self, raw: &RawPcmReceiver) -> Result<Vec<u8>, mpsc::TryRecvError> {
        raw.try_recv()
    }
}

/// Plan 260 S1.3: the peak and the standby meter's window in one pass (a Linux
/// microphone standing by for the idle meter reads it).
fn record_levels(stats: &AudioCaptureStats, samples: &[f32]) {
    let (peak, sum_squares) = samples
        .iter()
        .fold((0.0_f32, 0.0_f32), |(peak, sum), sample| {
            (peak.max(sample.abs()), sum + sample * sample)
        });
    stats.record_live_peak(peak);
    if !samples.is_empty() {
        stats.record_level_window(peak, (sum_squares / samples.len() as f32).sqrt());
    }
}

fn observe_wall(
    time: &impl CaptureTime,
    clock_pair: &mut ClockPair,
    watch: &mut WallStepWatch,
    last_check: &mut Instant,
    rate_limit: bool,
) {
    let now = time.now();
    if rate_limit && now.saturating_duration_since(*last_check) < PULSE_WALL_CHECK_INTERVAL {
        return;
    }
    *last_check = now;
    let Some((sampled_now, wall_ns)) = time.wall_now() else {
        return;
    };
    let offset = wall_offset_ns(clock_pair, sampled_now, wall_ns);
    if watch.observe(classify_wall_offset(offset))
        && let Ok(next) = ClockPair::sample()
    {
        // Rare by design: a real step or a sustained drift. Logged so a
        // capture timeline jump can be matched to it.
        tracing::warn!(
            offset_us = (offset / 1_000) as i64,
            "Capture wall clock moved; the capture clock pair was re-taken"
        );
        *clock_pair = next;
    }
}

fn assemble_pcm(
    protocol: CaptureProtocol,
    clock_pair: ClockPair,
    metadata: mpsc::Receiver<String>,
    raw: RawPcmReceiver,
    output: mpsc::SyncSender<AudioFrame>,
    stop: &AtomicBool,
    stats: &AudioCaptureStats,
) -> Result<()> {
    assemble_pcm_with(
        &HostTime, protocol, clock_pair, metadata, raw, output, stop, stats,
    )
}

#[allow(clippy::too_many_arguments)]
fn assemble_pcm_with(
    time: &impl CaptureTime,
    protocol: CaptureProtocol,
    mut clock_pair: ClockPair,
    metadata: mpsc::Receiver<String>,
    raw: RawPcmReceiver,
    output: mpsc::SyncSender<AudioFrame>,
    stop: &AtomicBool,
    stats: &AudioCaptureStats,
) -> Result<()> {
    let mut clock = CaptureClock {
        anchors: VecDeque::new(),
        last_sequence: None,
        first_pts: None,
        last_end_pts: None,
        ahead: AheadClamps::default(),
        stall_run_frames: 0,
    };
    let mut queued = VecDeque::<u8>::new();
    let mut diagnostics = CaptureDiagnostics::default();
    // Pulse and DirectShow: the sample count and capture clock (see
    // `PulseTimeline`).
    let mut pulse = PulseTimeline::default();
    let mut steady_age = SteadyAge::default();
    let mut last_diagnostic = time.now();
    let mut wall_watch = WallStepWatch::default();
    let mut logged_dshow_format = false;
    let mut last_wall_check = time
        .now()
        .checked_sub(PULSE_WALL_CHECK_INTERVAL)
        .unwrap_or_else(|| time.now());
    while !stop.load(Ordering::Acquire) {
        let line = match metadata.recv_timeout(Duration::from_millis(10)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!("The capture worker stopped producing timestamped PCM")
            }
        };
        if diagnostics.worker_note(&line) {
            pulse.worker_drops += 1;
            continue;
        }
        if line.starts_with(DSHOW_BUFFERS) {
            // Once per open. The worker asks for 16 buffers; a driver may
            // settle on fewer, and then a shorter stall loses audio (#3214).
            tracing::info!(
                count = integer(&line, "count=").unwrap_or_default(),
                bytes = integer(&line, "bytes=").unwrap_or_default(),
                "DirectShow microphone buffers"
            );
            continue;
        }
        if line.contains("VIDEORC_DSHOW_CLOCK_INVALID") {
            bail!(
                "DirectShow could not map the selected device capture clock{}",
                dshow_invalid_detail(&line)
            );
        }
        if line.contains("VIDEORC_DSHOW_CLOCK version=") {
            observe_wall(
                time,
                &mut clock_pair,
                &mut wall_watch,
                &mut last_wall_check,
                false,
            );
            clock.push(dshow_anchor(&line, &clock_pair)?)?;
            if !logged_dshow_format {
                logged_dshow_format = true;
                // Once per worker: what the device delivers, which a field
                // bundle could not tell (#3214).
                tracing::info!(
                    rate = integer(&line, "rate=").unwrap_or_default(),
                    channels = integer(&line, "channels=").unwrap_or_default(),
                    bits = integer(&line, "bits=").unwrap_or_default(),
                    format = integer(&line, "format=").unwrap_or_default(),
                    packet_frames = integer(&line, "frames=").unwrap_or_default(),
                    "DirectShow microphone format"
                );
            }
            continue;
        }
        if line.contains("VIDEORC_AVF_CLOCK_INVALID") {
            bail!("AVFoundation could not convert the selected device capture clock");
        }
        if line.contains("VIDEORC_AVF_CLOCK version=") {
            let anchor = avf_anchor(&line, &clock_pair)?;
            diagnostics.input(&line, anchor)?;
            clock.push(anchor)?;
            continue;
        }
        let mut packet = parse_pcm_description(&line)?;
        if protocol == CaptureProtocol::Pulse {
            observe_wall(
                time,
                &mut clock_pair,
                &mut wall_watch,
                &mut last_wall_check,
                true,
            );
            let stamp = packet
                .pts
                .min(latest_pulse_stamp(&clock_pair, time.now(), packet.frames));
            let (position, captured) = pulse.place(stamp, packet.frames);
            packet.pts = position;
            clock.push(pulse_anchor(
                position,
                captured,
                packet.frames,
                &clock_pair,
            )?)?;
        }
        let mut clock_pts = packet.pts;
        let mut realign = false;
        if protocol == CaptureProtocol::DirectShow {
            match pulse.place_delivery_stamped(packet.pts, packet.frames, DSHOW_DROPOUT_FRAMES) {
                Some(placed) => (packet.pts, clock_pts) = placed,
                None => realign = true,
            }
        }
        let wanted = packet.frames * 8;
        // FFmpeg logs the record and writes its PCM from different threads, so
        // the PCM may trail it by as long as the packet may age (Pulse: the
        // worker stopped on a loaded Linux desktop at 100 ms, retest 153).
        let match_budget = max_capture_age(protocol);
        let deadline = time.now() + match_budget;
        while queued.len() < wanted {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            // Receive before judging the deadline: after this thread was
            // descheduled, PCM that arrived in time is already queued.
            match time.recv_pcm(&raw, Duration::from_millis(5)) {
                Ok(bytes) => {
                    queued.extend(bytes);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("Capture PCM ended in a partial timestamped packet")
                }
            }
            if time.now() >= deadline {
                // The thread can lose the CPU between the receive above and
                // this check. PCM that landed in that gap came in time: take
                // it, and refuse only when nothing is queued.
                match time.try_recv_pcm(&raw) {
                    Ok(bytes) => {
                        queued.extend(bytes);
                        continue;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        bail!("Capture PCM ended in a partial timestamped packet")
                    }
                }
                bail!(
                    "Capture PCM did not match its timestamp metadata within {}ms",
                    match_budget.as_millis()
                );
            }
        }
        let bytes: Vec<_> = queued.drain(..wanted).collect();
        let samples: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().expect("four-byte PCM sample")))
            .collect();
        if samples.iter().any(|sample| !sample.is_finite()) {
            bail!("Capture PCM contains a non-finite sample");
        }
        if realign {
            clock.skip_realigned(packet)?;
            stats.record_dropped_frames(packet.frames as u64);
            diagnostics.dropped(
                CaptureDrop::Realign,
                packet.frames as u64,
                Duration::ZERO,
                time.now(),
            );
            continue;
        }
        diagnostics.pcm(packet, clock.last_end_pts);
        let Some((timestamp_micros, captured_at)) = clock.map_at(packet, clock_pts, time.now())?
        else {
            stats.record_dropped_frames(packet.frames as u64);
            diagnostics.dropped(
                CaptureDrop::AfterStall,
                packet.frames as u64,
                Duration::ZERO,
                time.now(),
            );
            continue;
        };
        if time.now().saturating_duration_since(last_diagnostic) >= Duration::from_secs(5) {
            tracing::info!(
                packets = diagnostics.packets,
                input_frames = diagnostics.input_frames,
                input_rate = diagnostics.input_rate,
                native_overwritten = diagnostics.native_overwritten,
                input_gap_us = diagnostics.input_gap_us,
                max_input_gap_us = diagnostics.max_input_gap_us,
                pcm_frames = diagnostics.pcm_frames,
                pcm_gap_frames = diagnostics.pcm_gap_frames,
                max_pcm_gap_frames = diagnostics.max_pcm_gap_frames,
                stale_dropped_frames = diagnostics.stale_dropped_frames,
                queue_full_dropped_frames = diagnostics.queue_full_dropped_frames,
                after_stall_dropped_frames = diagnostics.after_stall_dropped_frames,
                realign_dropped_frames = diagnostics.realign_dropped_frames,
                worker_rtbuffer_dropped_packets = diagnostics.worker_rtbuffer_dropped_packets,
                held_late_packets = pulse.delivery.held_late,
                lost_audio_events = pulse.delivery.lost,
                realigned_packets = pulse.delivery.realigned,
                clock_resyncs = pulse.delivery.resynced,
                ahead_clamped_packets = clock.ahead.packets,
                max_ahead_us = clock.ahead.max.as_micros() as u64,
                "Capture worker interval diagnostics"
            );
            last_diagnostic = time.now();
        }
        if captured_at > time.now() {
            thread::sleep(captured_at.saturating_duration_since(time.now()));
        }
        let age = time.now().saturating_duration_since(captured_at);
        let length = Duration::from_micros(packet.frames as u64 * 1_000_000 / 48_000);
        if protocol == CaptureProtocol::Pulse
            && let Some(steady) = steady_age.observe(age + length, length)
        {
            stats.settle_hand_over_age(steady);
            tracing::info!(
                steady_age_ms = steady.as_millis() as u64,
                "Pulse microphone age when it arrives"
            );
        }
        if age > steady_age.stale_after(protocol) {
            stats.record_dropped_frames(packet.frames as u64);
            diagnostics.dropped(CaptureDrop::Stale, packet.frames as u64, age, time.now());
            continue;
        }
        stats.record_captured_frames(packet.frames as u64);
        record_levels(stats, &samples);
        match output.try_send(AudioFrame {
            timestamp_micros,
            captured_within: None,
            captured_at,
            sample_rate: 48000,
            channels: 2,
            samples,
        }) {
            Ok(()) => diagnostics.delivered(),
            Err(mpsc::TrySendError::Full(_)) => {
                stats.record_dropped_frames(packet.frames as u64);
                diagnostics.dropped(
                    CaptureDrop::QueueFull,
                    packet.frames as u64,
                    time.now().saturating_duration_since(captured_at),
                    time.now(),
                );
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn future_pcm_validation_uses_accepted_clock_uncertainty() {
        let now = Instant::now();
        for (ahead, accepted) in [(1_900, true), (2_100, false)] {
            let mut clock = CaptureClock {
                anchors: VecDeque::from([CaptureAnchor {
                    pts_us: 0,
                    captured_start: now - Duration::from_millis(10) + Duration::from_micros(ahead),
                    input_duration: Some(Duration::from_millis(10)),
                    uncertainty: Duration::from_millis(2),
                    stamp_jitter: Duration::ZERO,
                }]),
                last_sequence: None,
                first_pts: None,
                last_end_pts: None,
                ahead: AheadClamps::default(),
                stall_run_frames: 0,
            };
            let result = clock.interval(
                PcmDescription {
                    sequence: 0,
                    pts: 0,
                    frames: 480,
                },
                now,
            );
            assert_eq!(result.is_ok(), accepted);
        }
    }

    #[test]
    fn a_named_clock_refusal_is_the_stop_reason_not_ffmpegs_generic_error_line() {
        // The worker prints the named check first; FFmpeg's demux error
        // follows. The reader must record the named one so a stop is never
        // reported as "Invalid data found when processing input".
        assert_eq!(
            stderr_line_failure(
                "[dshow @ 0x1] VIDEORC_DSHOW_CLOCK_INVALID reason=wall-bracket sample_100ns=1 graph_100ns=2 wall_bracket_100ns=24000 bytes=3840"
            )
            .as_deref(),
            Some(
                "DirectShow could not map the selected device capture clock (reason=wall-bracket sample_100ns=1 graph_100ns=2 wall_bracket_100ns=24000 bytes=3840)"
            )
        );
        assert_eq!(
            stderr_line_failure("VIDEORC_AVF_CLOCK_INVALID").as_deref(),
            Some("AVFoundation could not convert the selected device capture clock")
        );
        assert_eq!(
            stderr_line_failure(
                "[in#0/dshow @ 0x1] Error during demuxing: Invalid data found when processing input"
            )
            .as_deref(),
            Some(
                "[in#0/dshow @ 0x1] Error during demuxing: Invalid data found when processing input"
            )
        );
        assert_eq!(
            stderr_line_failure("VIDEORC_DSHOW_CLOCK version=1 sample_100ns=0 bytes=3840"),
            None
        );
        assert_eq!(stderr_line_failure("size=  12kB time=00:00:01"), None);
    }

    const TEST_DEVICE_NAME: &str = "Digital Microphone (2- Cirrus Logic High Definition Audio)";
    const TEST_DEVICE_MONIKER: &str =
        "@device_cm_{33D9A762-90C8-11D0-BD43-00A0C911CE86}\\wave_{ABC}";

    fn worker_slots() -> (StderrTail, Failure, Failure) {
        (
            Arc::new(Mutex::new(WorkerStderrTail::new(vec![
                TEST_DEVICE_NAME.into(),
                TEST_DEVICE_MONIKER.into(),
            ]))),
            Arc::default(),
            Arc::default(),
        )
    }

    #[test]
    fn a_stderr_diagnostic_then_valid_pcm_then_an_assembler_refusal_stops_on_the_refusal() {
        // #3214 review: FFmpeg prints a line that mentions an error and PCM
        // keeps flowing; the assembler refuses a later packet. The loss log
        // says "The capture stopped because" the refusal, never the earlier
        // line, and no reason the worker records names the device.
        let (tail, failure, stop_cause) = worker_slots();
        record_stderr_failure(
            &format!(
                "[dshow @ 0x1] Error setting buffer size on \"{TEST_DEVICE_NAME}\" ({TEST_DEVICE_MONIKER}); using the default"
            ),
            &tail,
            &failure,
            &stop_cause,
        );
        let diagnostic = failure.lock().unwrap().clone().unwrap();
        assert_eq!(
            diagnostic,
            "[dshow @ 0x1] Error setting buffer size on \"<device>\" (<device>); using the default"
        );
        assert_eq!(*stop_cause.lock().unwrap(), None, "a diagnostic is no stop");

        // One valid DirectShow packet, then one with a non-finite sample.
        let pair = ClockPair::sample().unwrap();
        let (meta_tx, meta_rx) = mpsc::channel();
        let (raw_tx, raw_rx) = raw_pcm_queue();
        for (n, delivered_ago_ms) in [(0_i64, 40_i128), (1, 20)] {
            let wall_100ns = (pair.wall_ns - delivered_ago_ms * 1_000_000) / 100;
            meta_tx
                .send(format!(
                    "VIDEORC_DSHOW_CLOCK version=1 sample_100ns={} graph_100ns={} wall_before_100ns={wall_100ns} wall_after_100ns={wall_100ns} bytes=3840 frames=960 rate=48000 channels=2 bits=16 format=1",
                    n * 200_000,
                    (n + 1) * 200_000,
                ))
                .unwrap();
            meta_tx.send(pcm(n as u64, n * 960, 960)).unwrap();
            let mut bytes: Vec<u8> = (0..1920).flat_map(|_| 0.25f32.to_le_bytes()).collect();
            if n == 1 {
                bytes[..4].copy_from_slice(&f32::NAN.to_le_bytes());
            }
            raw_tx.try_send(&bytes).unwrap();
        }
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let result = assemble_pcm_with(
            &FrozenTime {
                now: pair.monotonic,
                wall_ns: pair.wall_ns,
            },
            CaptureProtocol::DirectShow,
            pair,
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &AudioCaptureStats::default(),
        );
        assert_eq!(
            out_rx.try_iter().count(),
            1,
            "the valid packet was delivered"
        );
        let refusal = result.unwrap_err().to_string();
        assert!(refusal.contains("non-finite"), "{refusal}");
        drop((meta_tx, raw_tx));

        // What `open`'s assembler thread records as it ends.
        fail_terminal(&failure, &stop_cause, refusal.clone());
        assert_eq!(*stop_cause.lock().unwrap(), Some(refusal));
        assert_eq!(
            *failure.lock().unwrap(),
            Some(diagnostic),
            "the readiness reason still leads with what came first"
        );
    }

    #[test]
    fn a_named_clock_refusal_is_the_redacted_stop_cause_and_the_first_one_wins() {
        let (tail, failure, stop_cause) = worker_slots();
        record_stderr_failure(
            &format!(
                "[dshow @ 0x1] VIDEORC_DSHOW_CLOCK_INVALID reason=wall-bracket device={TEST_DEVICE_MONIKER}"
            ),
            &tail,
            &failure,
            &stop_cause,
        );
        let expected = Some(
            "DirectShow could not map the selected device capture clock (reason=wall-bracket device=<device>)"
                .to_string(),
        );
        assert_eq!(*stop_cause.lock().unwrap(), expected);
        assert_eq!(*failure.lock().unwrap(), expected);
        // FFmpeg's generic demux line and the assembler's EOF follow it.
        record_stderr_failure(
            "[in#0/dshow @ 0x1] Error during demuxing: Invalid data found when processing input",
            &tail,
            &failure,
            &stop_cause,
        );
        fail_terminal(
            &failure,
            &stop_cause,
            "The capture worker stopped producing timestamped PCM",
        );
        assert_eq!(*stop_cause.lock().unwrap(), expected);
        assert_eq!(*failure.lock().unwrap(), expected);
    }

    #[test]
    fn a_stop_reason_never_carries_part_of_the_device_name() {
        // The named refusal is cut at 200 characters and FFmpeg's own error
        // lines at 512: a moniker across either cut is still redacted.
        for (before, cut) in [
            ("VIDEORC_DSHOW_CLOCK_INVALID reason=", 200),
            ("Error ", 512),
        ] {
            let (tail, failure, stop_cause) = worker_slots();
            let line = format!("{before}{} {TEST_DEVICE_MONIKER}", "x".repeat(cut - 20));
            record_stderr_failure(&line, &tail, &failure, &stop_cause);
            let reason = failure.lock().unwrap().clone().unwrap();
            assert!(!reason.contains("@device"), "{reason}");
        }
        // The assembler can quote the record it refused.
        let (tail, failure, stop_cause) = worker_slots();
        let error = integer(&format!("rate=oops {TEST_DEVICE_NAME}"), "rate=").unwrap_err();
        assert!(error.to_string().contains(TEST_DEVICE_NAME));
        record_assembler_failure(&error, &tail, &failure, &stop_cause);
        for slot in [failure, stop_cause] {
            let reason = slot.lock().unwrap().clone().unwrap();
            assert!(reason.contains("<device>"), "{reason}");
            assert!(!reason.contains("Cirrus"), "{reason}");
        }
    }

    #[test]
    fn an_assembler_refusal_never_names_the_device_it_quotes() {
        // #3214 review: a moniker's backslashes were escaped, and a long one
        // cut, before the reason was redacted.
        let pnp = format!(
            "@device_pnp_\\\\?\\usb#vid_046d&pid_082d&mi_02#{}#{{65e8773d-8f56-11d0-a3b9-00a0c9223196}}\\global",
            "7&2f1c9e5b&0&0002".repeat(4)
        );
        assert!(pnp.len() > 80);
        // A friendly name that is part of the moniker is redacted after it.
        for (name, moniker) in [
            (TEST_DEVICE_NAME, TEST_DEVICE_MONIKER),
            ("wave", TEST_DEVICE_MONIKER),
            ("usb", pnp.as_str()),
            ("global", pnp.as_str()),
        ] {
            for line in [
                format!("rate={moniker}"),
                format!("{} rate={moniker}", "x".repeat(1_000)),
                format!("{} {moniker}", "x".repeat(1_000)),
            ] {
                let tail: StderrTail = Arc::new(Mutex::new(WorkerStderrTail::new(vec![
                    name.into(),
                    moniker.into(),
                ])));
                let (failure, stop_cause) = (Failure::default(), Failure::default());
                let error = integer(&line, "rate=").unwrap_err();
                record_assembler_failure(&error, &tail, &failure, &stop_cause);
                for slot in [failure, stop_cause] {
                    let reason = slot.lock().unwrap().clone().unwrap();
                    for part in ["@device", "{ABC}", "vid_046d", "2f1c9e5b", "65e8773d"] {
                        assert!(!reason.contains(part), "{name}: {reason}");
                    }
                    assert!(reason.len() <= ASSEMBLER_REASON_BYTES + '…'.len_utf8());
                }
            }
        }
    }

    #[test]
    fn a_named_refusal_is_recorded_before_the_assembler_can_read_it() {
        // A queue that takes nothing shows the order: the refusal is already
        // the stop cause when its record is offered to the assembler.
        let (tail, failure, stop_cause) = worker_slots();
        let (metadata_tx, _metadata_rx) = mpsc::sync_channel(0);
        assert!(!relay_stderr_line(
            &format!("VIDEORC_DSHOW_CLOCK_INVALID reason=wall-bracket {TEST_DEVICE_MONIKER}"),
            &metadata_tx,
            &tail,
            &failure,
            &stop_cause,
        ));
        assert_eq!(
            stop_cause.lock().unwrap().as_deref(),
            Some(
                "DirectShow could not map the selected device capture clock (reason=wall-bracket <device>)"
            )
        );
    }

    #[test]
    fn stderr_tail_keeps_the_last_diagnostic_lines_redacted_and_bounded() {
        // Plan 195 S1: a readiness failure carries what FFmpeg said, without
        // the device name or its moniker, and never the metadata stream.
        let mut tail = WorkerStderrTail::new(vec![
            "Digital Microphone (2- Cirrus Logic High Definition Audio)".into(),
            "@device_cm_{33D9A762-90C8-11D0-BD43-00A0C911CE86}\\wave_{ABC}".into(),
        ]);
        assert_eq!(tail.render(), None);
        tail.push("");
        tail.push(&metadata());
        tail.push(&pcm(0, 0, 480));
        assert_eq!(tail.render(), None, "metadata never enters the tail");
        tail.push(
            "[dshow @ 0x1] Could not open \"Digital Microphone (2- Cirrus Logic High Definition Audio)\"",
        );
        tail.push("[dshow @ 0x1] Selecting pin Capture on @device_cm_{33D9A762-90C8-11D0-BD43-00A0C911CE86}\\wave_{ABC}");
        let rendered = tail.render().unwrap();
        assert!(
            rendered.contains("Could not open \"<device>\""),
            "{rendered}"
        );
        assert!(rendered.contains("pin Capture on <device>"), "{rendered}");
        assert!(!rendered.contains("Cirrus"), "{rendered}");
        assert!(!rendered.contains("wave_"), "{rendered}");
        for index in 0..10 {
            tail.push(&format!("line {index} {}", "x".repeat(200)));
        }
        let rendered = tail.render().unwrap();
        assert!(rendered.starts_with("line 7 "), "{rendered}");
        assert!(
            rendered.len() <= STDERR_TAIL_BYTES + '…'.len_utf8(),
            "{}",
            rendered.len()
        );
        assert!(
            !rendered.contains("line 6 "),
            "only the last three lines stay"
        );
    }

    #[test]
    fn interval_diagnostics_distinguish_native_overwrite_and_pcm_gaps() {
        let now = Instant::now();
        let mut diagnostics = CaptureDiagnostics::default();
        for (pts, overwritten) in [(0, 0), (10_667, 0), (32_000, 1)] {
            let anchor = CaptureAnchor {
                pts_us: pts,
                captured_start: now,
                input_duration: Some(Duration::from_secs_f64(512.0 / 48_000.0)),
                uncertainty: Duration::ZERO,
                stamp_jitter: Duration::ZERO,
            };
            diagnostics
                .input(
                    &format!("frames=512 rate=48000 overwritten={overwritten}"),
                    anchor,
                )
                .unwrap();
        }
        assert_eq!(diagnostics.packets, 3);
        assert_eq!(diagnostics.input_frames, 1536);
        assert_eq!(diagnostics.native_overwritten, Some(1));
        assert_eq!(diagnostics.input_gap_us, 10667);
        assert_eq!(diagnostics.max_input_gap_us, 10667);
        diagnostics.pcm(
            PcmDescription {
                sequence: 2,
                pts: 1536,
                frames: 512,
            },
            Some(1024),
        );
        assert_eq!(diagnostics.pcm_gap_frames, 512);
        assert_eq!(diagnostics.max_pcm_gap_frames, 512);
    }

    fn pair(now: Instant) -> ClockPair {
        ClockPair {
            monotonic: now,
            host_ns: Some(1_000_000_000),
            wall_ns: 1_000_000_000,
            uncertainty: Duration::ZERO,
        }
    }
    fn clock(now: Instant) -> CaptureClock {
        CaptureClock {
            anchors: VecDeque::from([CaptureAnchor {
                pts_us: 0,
                captured_start: now - Duration::from_millis(40),
                input_duration: Some(Duration::from_millis(40)),
                uncertainty: Duration::ZERO,
                stamp_jitter: Duration::ZERO,
            }]),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        }
    }
    fn pcm(n: u64, pts: i64, frames: usize) -> String {
        format!(
            "[Parsed_ashowinfo_2] n:{n} pts:{pts} pts_time:0 fmt:flt channels:2 chlayout:stereo rate:48000 nb_samples:{frames} checksum:0"
        )
    }
    fn metadata() -> String {
        "VIDEORC_AVF_CLOCK version=1 pts_us=0 host_ns=980000000 callback_ns=990000000 frames=480 rate=48000".into()
    }

    #[test]
    fn refuses_missing_first_metadata_duplicate_overlap_and_sequence_gaps() {
        let now = Instant::now();
        let first = PcmDescription {
            sequence: 0,
            pts: 0,
            frames: 480,
        };
        assert!(
            clock(now)
                .interval(
                    PcmDescription {
                        sequence: 1,
                        ..first
                    },
                    now
                )
                .is_err()
        );
        for (sequence, pts) in [(0, 0), (1, 0), (1, 240), (2, 480)] {
            let mut clock = clock(now);
            clock.interval(first, now).unwrap();
            assert!(
                clock
                    .interval(
                        PcmDescription {
                            sequence,
                            pts,
                            frames: 480
                        },
                        now
                    )
                    .is_err()
            );
        }
        let mut clock = clock(now);
        let (_, end) = clock.interval(first, now).unwrap();
        let (timestamp, next) = clock
            .interval(
                PcmDescription {
                    sequence: 1,
                    pts: 960,
                    frames: 480,
                },
                now,
            )
            .unwrap();
        assert_eq!(timestamp, 20_000);
        assert_eq!(next.duration_since(end), Duration::from_millis(20));
    }

    #[test]
    fn pcm_format_and_capture_clock_are_fail_closed() {
        assert_eq!(parse_pcm_description(&pcm(0, 0, 480)).unwrap().frames, 480);
        assert_eq!(
            parse_pcm_description(&pcm(0, 0, 48_000)).unwrap().frames,
            48_000,
            "a one-second packet is the bound (plan 195 W2)"
        );
        for malformed in [
            pcm(0, 0, 0),
            pcm(0, -1, 480),
            pcm(0, 0, 48_001),
            pcm(0, 0, 480).replace("flt", "s16"),
            pcm(0, 0, 480).replace("channels:2", "channels:1"),
            pcm(0, 0, 480).replace("rate:48000", "rate:44100"),
        ] {
            assert!(parse_pcm_description(&malformed).is_err());
        }
        let pair = pair(Instant::now());
        assert!(avf_anchor(&metadata(), &pair).is_ok());
        for malformed in [
            metadata().replace("version=1", "version=10"),
            metadata().replace("callback_ns=990000000", "callback_ns=970000000"),
            metadata().replace("host_ns=980000000", "host_ns=1"),
            metadata().replace("rate=48000", "rate=NaN"),
            metadata().replace("frames=480", "frames=0"),
        ] {
            assert!(avf_anchor(&malformed, &pair).is_err());
        }
        let now = Instant::now();
        let mut clock = clock(now);
        assert!(
            clock
                .push(CaptureAnchor {
                    pts_us: 10_000,
                    captured_start: now + Duration::from_millis(50),
                    input_duration: None,
                    uncertainty: Duration::ZERO,
                    stamp_jitter: Duration::ZERO,
                })
                .is_err()
        );
        assert!(
            CaptureClock {
                anchors: VecDeque::new(),
                ..super::tests::clock(now)
            }
            .interval(
                PcmDescription {
                    sequence: 0,
                    pts: 0,
                    frames: 480
                },
                now
            )
            .is_err()
        );
    }

    fn assembled(
        raw_bytes: Vec<Vec<u8>>,
        description: String,
        anchor: String,
        start: Instant,
    ) -> (Result<()>, Vec<AudioFrame>, Arc<AudioCaptureStats>) {
        let (meta_tx, meta_rx) = mpsc::channel();
        meta_tx.send(anchor).unwrap();
        meta_tx.send(description).unwrap();
        drop(meta_tx);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        for bytes in raw_bytes {
            raw_tx.try_send(&bytes).unwrap();
        }
        drop(raw_tx);
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let stats = Arc::new(AudioCaptureStats::default());
        let result = assemble_pcm(
            CaptureProtocol::AvFoundation,
            pair(start),
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        (result, out_rx.try_iter().collect(), stats)
    }

    #[test]
    fn pcm_framing_handles_partial_reads_and_rejects_truncated_or_nonfinite_packets() {
        let bytes: Vec<u8> = (0..960).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        let (_, frames, stats) = assembled(
            vec![
                bytes[..3].to_vec(),
                bytes[3..1000].to_vec(),
                bytes[1000..].to_vec(),
            ],
            pcm(0, 0, 480),
            metadata(),
            Instant::now(),
        );
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].samples, vec![0.25; 960]);
        assert_eq!(stats.captured_frames(), 480);
        let (result, frames, _) = assembled(
            vec![bytes[..bytes.len() - 1].to_vec()],
            pcm(0, 0, 480),
            metadata(),
            Instant::now(),
        );
        assert!(result.unwrap_err().to_string().contains("partial"));
        assert!(frames.is_empty());
        let mut bad = bytes;
        bad[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        let (result, frames, _) = assembled(vec![bad], pcm(0, 0, 480), metadata(), Instant::now());
        assert!(result.unwrap_err().to_string().contains("non-finite"));
        assert!(frames.is_empty());
    }

    /// A `VIDEORC_DSHOW_CLOCK` record for a packet of `frames` s16 stereo
    /// frames whose capture started `started_ago` before the callback that
    /// delivered it, the callback being `pair.monotonic`.
    fn dshow_clock_line(
        pair: &ClockPair,
        sample_100ns: i64,
        frames: i64,
        started_ago: Duration,
    ) -> String {
        let callback_wall_100ns = pair.wall_ns / 100;
        let graph_100ns = sample_100ns + started_ago.as_nanos() as i64 / 100;
        format!(
            "VIDEORC_DSHOW_CLOCK version=1 sample_100ns={sample_100ns} graph_100ns={graph_100ns} wall_before_100ns={callback_wall_100ns} wall_after_100ns={callback_wall_100ns} bytes={} frames={frames} rate=48000 channels=2 bits=16 format=1",
            frames * 4
        )
    }

    #[test]
    fn a_big_directshow_packet_handed_over_at_its_end_is_fresh_pcm() {
        // Plan 195 W2: a driver that ignores the 20 ms request and delivers
        // 500 ms packets. Each packet's first sample is 500 ms old when the
        // callback runs; the packet is judged by its end, which is now.
        let pair = ClockPair::sample().unwrap();
        let packet = Duration::from_millis(500);
        let anchor = dshow_anchor(&dshow_clock_line(&pair, 0, 24_000, packet), &pair).unwrap();
        assert_eq!(anchor.input_duration, Some(packet));
        // The wall clock is exported in 100 ns units, so the start may sit
        // under 100 ns from the exact instant.
        let expected_start = pair.monotonic - packet;
        let skew = if anchor.captured_start >= expected_start {
            anchor.captured_start - expected_start
        } else {
            expected_start - anchor.captured_start
        };
        assert!(skew < Duration::from_micros(1), "{skew:?}");
        let bytes: Vec<u8> = (0..48_000).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        let (meta_tx, meta_rx) = mpsc::channel();
        meta_tx
            .send(dshow_clock_line(&pair, 0, 24_000, packet))
            .unwrap();
        meta_tx.send(pcm(0, 0, 24_000)).unwrap();
        drop(meta_tx);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        raw_tx.try_send(&bytes).unwrap();
        drop(raw_tx);
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let stats = Arc::new(AudioCaptureStats::default());
        let result = assemble_pcm(
            CaptureProtocol::DirectShow,
            pair,
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        assert!(
            result
                .as_ref()
                .err()
                .is_some_and(|error| error.to_string().contains("stopped producing")),
            "the fixture ends at EOF, not at a rejection: {result:?}"
        );
        let frames: Vec<AudioFrame> = out_rx.try_iter().collect();
        assert_eq!(frames.len(), 1, "the 500 ms packet is fresh, not stale");
        assert_eq!(frames[0].samples.len(), 48_000);
        assert_eq!(stats.captured_frames(), 24_000);
        assert_eq!(stats.dropped_frames(), 0);
        assert!(frames[0].captured_at.elapsed() < MAX_CAPTURE_AGE);
    }

    /// Assembles one 20 ms DirectShow packet whose callback ran `delivered_ago`
    /// before the worker reads it, on a frozen clock. Returns the frames sent
    /// on and the frames dropped.
    fn assemble_late_directshow_packet(delivered_ago: Duration) -> (Vec<AudioFrame>, u64) {
        let pair = ClockPair::sample().unwrap();
        let callback_wall_100ns = (pair.wall_ns - delivered_ago.as_nanos() as i128) / 100;
        let (meta_tx, meta_rx) = mpsc::channel();
        meta_tx
            .send(format!(
                "VIDEORC_DSHOW_CLOCK version=1 sample_100ns=0 graph_100ns=200000 wall_before_100ns={callback_wall_100ns} wall_after_100ns={callback_wall_100ns} bytes=3840 frames=960 rate=48000 channels=2 bits=16 format=1"
            ))
            .unwrap();
        meta_tx.send(pcm(0, 0, 960)).unwrap();
        drop(meta_tx);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        let bytes: Vec<u8> = (0..1920).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        raw_tx.try_send(&bytes).unwrap();
        drop(raw_tx);
        let frozen = FrozenTime {
            now: pair.monotonic,
            wall_ns: pair.wall_ns,
        };
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let stats = AudioCaptureStats::default();
        let result = assemble_pcm_with(
            &frozen,
            CaptureProtocol::DirectShow,
            pair,
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        assert!(
            result
                .as_ref()
                .err()
                .is_some_and(|error| error.to_string().contains("stopped producing")),
            "the fixture ends at EOF, not at a rejection: {result:?}"
        );
        let frames: Vec<AudioFrame> = out_rx.try_iter().collect();
        assert_eq!(
            frames.len() as u64 * 960 + stats.dropped_frames(),
            960,
            "the packet is either sent on or counted as dropped"
        );
        (frames, stats.dropped_frames())
    }

    #[test]
    fn a_directshow_packet_late_by_a_laptop_stall_still_reaches_the_bus() {
        // Laptop run 10: a fifth-of-a-second stall while streaming handed a
        // 20 ms packet over more than 100 ms after its end. The bus waits
        // 150 ms (and was itself running behind), so the worker keeps it.
        let (frames, dropped) = assemble_late_directshow_packet(Duration::from_millis(180));
        assert_eq!(dropped, 0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].samples, vec![0.25; 1920]);

        // Past the 250 ms budget it is stale, as on Linux.
        let (frames, dropped) = assemble_late_directshow_packet(Duration::from_millis(300));
        assert!(frames.is_empty());
        assert_eq!(dropped, 960);
        assert_eq!(
            max_capture_age(CaptureProtocol::DirectShow),
            max_capture_age(CaptureProtocol::Pulse)
        );
        assert_eq!(
            max_capture_age(CaptureProtocol::AvFoundation),
            MAX_CAPTURE_AGE
        );
    }

    #[test]
    fn a_dropped_packet_is_counted_by_its_cause_and_logged_once_a_second() {
        let start = Instant::now();
        let mut diagnostics = CaptureDiagnostics::default();
        diagnostics.dropped(CaptureDrop::Stale, 960, Duration::from_millis(260), start);
        assert_eq!(diagnostics.last_drop_logged, Some(start));
        let later = start + Duration::from_millis(400);
        diagnostics.dropped(
            CaptureDrop::QueueFull,
            480,
            Duration::from_millis(30),
            later,
        );
        // Inside the second: counted, not logged again.
        assert_eq!(diagnostics.last_drop_logged, Some(start));
        // The bus reads the queue again.
        diagnostics.delivered();
        let next = start + Duration::from_millis(1_100);
        diagnostics.dropped(CaptureDrop::QueueFull, 480, Duration::from_millis(30), next);
        assert_eq!(diagnostics.last_drop_logged, Some(next));
        assert_eq!(diagnostics.stale_dropped_frames, 960);
        assert_eq!(diagnostics.queue_full_dropped_frames, 960);
    }

    #[test]
    fn an_idle_meter_worker_logs_a_full_queue_once() {
        // The idle meter's worker: 16 packets fill the queue, then nothing
        // reads it. A minute of 20 ms packets is counted, not logged each
        // second.
        let start = Instant::now();
        let mut diagnostics = CaptureDiagnostics::default();
        for _ in 0..16 {
            diagnostics.delivered();
        }
        for packet in 0..3_000 {
            diagnostics.dropped(
                CaptureDrop::QueueFull,
                960,
                Duration::from_millis(2),
                start + Duration::from_millis(packet * 20),
            );
        }
        assert_eq!(diagnostics.last_drop_logged, Some(start));
        assert_eq!(diagnostics.queue_full_dropped_frames, 3_000 * 960);

        // A session reads it again: the next full queue is logged.
        diagnostics.delivered();
        let read = start + Duration::from_secs(61);
        diagnostics.dropped(CaptureDrop::QueueFull, 960, Duration::from_millis(2), read);
        assert_eq!(diagnostics.last_drop_logged, Some(read));

        // A stale drop is always worth a line, read or not.
        let stale = read + Duration::from_secs(2);
        diagnostics.dropped(CaptureDrop::Stale, 960, Duration::from_millis(260), stale);
        assert_eq!(diagnostics.last_drop_logged, Some(stale));
    }

    #[test]
    fn a_burst_after_a_capture_stall_may_stamp_two_buffers_in_one_millisecond() {
        // Intel SST under a 250 ms stall of the worker: (stamp ms, graph read
        // after it ms, callback ms). #105 waited 276 ms; the burst after the
        // stall stamped #106 and #107 in the same millisecond, which stopped
        // the microphone as "Capture clock regressed".
        let start = Instant::now();
        let records = [
            (2302, 18.0, 0.0),
            (2319, 276.0, 275.9),
            (2595, 50.0, 325.9),
            (2595, 55.0, 329.9),
            (2609, 44.0, 334.6),
            (2630, 40.0, 350.1),
            (2670, 19.0, 369.3),
        ];
        let anchor =
            |stamp_ms: i64, delay_ms: f64, callback_ms: f64, jitter: Duration| CaptureAnchor {
                pts_us: stamp_ms * 1000,
                captured_start: start
                    + Duration::from_secs(1)
                    + Duration::from_secs_f64(callback_ms / 1000.0)
                    - Duration::from_secs_f64(delay_ms / 1000.0),
                input_duration: Some(Duration::from_millis(20)),
                uncertainty: jitter,
                stamp_jitter: jitter,
            };
        let mut clock = CaptureClock {
            anchors: VecDeque::new(),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        for (stamp, delay, callback) in records {
            clock
                .push(anchor(stamp, delay, callback, DSHOW_STAMP_JITTER))
                .unwrap();
        }
        let kept: Vec<_> = clock.anchors.iter().map(|anchor| anchor.pts_us).collect();
        assert_eq!(
            kept,
            [
                2_302_000, 2_319_000, 2_595_000, 2_609_000, 2_630_000, 2_670_000
            ]
        );
        // A stamp further back than the jitter allowance is a broken clock.
        assert!(
            clock
                .push(anchor(2655, 19.0, 380.0, DSHOW_STAMP_JITTER))
                .unwrap_err()
                .to_string()
                .contains("regressed")
        );
        // A stamp that advances while its mapped start falls back more than
        // the allowance describes stale audio: refused, not skipped. Here the
        // stamp moves 500 ms on and the mapped start 460 ms back.
        assert!(
            clock
                .push(anchor(3170, 19.0 + 460.0, 369.3, DSHOW_STAMP_JITTER))
                .unwrap_err()
                .to_string()
                .contains("regressed")
        );
        // The same stamp with its mapped start well behind is refused too.
        assert!(
            clock
                .push(anchor(2670, 19.0, 369.3 - 50.0, DSHOW_STAMP_JITTER))
                .unwrap_err()
                .to_string()
                .contains("regressed")
        );
        // And with its mapped start well ahead: a stuck stamp, not a burst.
        assert!(
            clock
                .push(anchor(2670, 19.0, 369.3 + 50.0, DSHOW_STAMP_JITTER))
                .unwrap_err()
                .to_string()
                .contains("regressed")
        );
        // Exact device clocks (AVFoundation, Pulse) never repeat a stamp.
        let mut exact = CaptureClock {
            anchors: VecDeque::new(),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        exact
            .push(anchor(2595, 50.0, 325.9, Duration::ZERO))
            .unwrap();
        assert!(
            exact
                .push(anchor(2595, 55.0, 329.9, Duration::ZERO))
                .is_err()
        );
    }

    /// Contiguous 20 ms PCM from 20 ms DirectShow packets stamped at delivery:
    /// packet `n` is stamped `late_ms[n]` after its sample-count position and
    /// read from the graph clock 20 ms later. FFmpeg carries the stamp into
    /// the PCM `pts`; `placed` runs it through the production placement. Returns
    /// each packet's sample position.
    fn delivery_stamped_intervals(
        late_ms: &[i64],
        stamp_jitter: Duration,
        placed: bool,
    ) -> Result<Vec<i64>> {
        let pair = ClockPair::sample().unwrap();
        let mut clock = CaptureClock {
            anchors: VecDeque::new(),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        let count = late_ms.len() as i64;
        let mut timeline = PulseTimeline::default();
        let mut positions = Vec::new();
        // The worker prints each packet's clock record just before its PCM.
        for (n, late) in late_ms.iter().enumerate() {
            let sample_100ns = n as i64 * 200_000 + late * 10_000;
            let callback_wall_100ns =
                pair.wall_ns as i64 / 100 - (count - n as i64) * 200_000 + late * 10_000;
            let line = format!(
                "VIDEORC_DSHOW_CLOCK version=1 sample_100ns={sample_100ns} graph_100ns={} wall_before_100ns={callback_wall_100ns} wall_after_100ns={callback_wall_100ns} bytes=3840 frames=960 rate=48000 channels=2 bits=16 format=1",
                sample_100ns + 200_000
            );
            let mut anchor = dshow_anchor(&line, &pair)?;
            anchor.stamp_jitter = stamp_jitter;
            clock.push(anchor)?;
            let stamp = (n as i64 * 20 + late) * 48;
            let (position, clock_pts) = if placed {
                timeline
                    .place_delivery_stamped(stamp, 960, DSHOW_DROPOUT_FRAMES)
                    .context("packet dropped to realign the count")?
            } else {
                (stamp, stamp)
            };
            clock.interval_at(
                PcmDescription {
                    sequence: n as u64,
                    pts: position,
                    frames: 960,
                },
                clock_pts,
                pair.monotonic,
            )?;
            positions.push(position);
        }
        Ok(positions)
    }

    #[test]
    fn delivery_stamped_directshow_packets_map_within_their_stamp_jitter() {
        // Field Intel SST microphone, 60 s: the legacy wave filter stamps each
        // buffer from the 1 ms system clock at delivery, 0-4 ms around a
        // constant offset from the sample count, and FFmpeg carries each stamp
        // into the PCM `pts`.
        let field = [3, 0, 4, 1, 3, 0, 2, 4, 1, 0];
        let positions = delivery_stamped_intervals(&field, DSHOW_STAMP_JITTER, true).unwrap();
        assert!(
            positions.windows(2).all(|pair| pair[1] - pair[0] == 960),
            "jitter is not lost or doubled audio: {positions:?}"
        );
        // Taken raw, packet 1 starts 3 ms before packet 0 ends (field retest:
        // "Capture PCM metadata sequence regressed or skipped an interval").
        let raw = delivery_stamped_intervals(&field, DSHOW_STAMP_JITTER, false).unwrap_err();
        assert!(raw.to_string().contains("regressed"), "{raw:#}");
        let exact = delivery_stamped_intervals(&field, Duration::ZERO, true).unwrap_err();
        assert!(
            exact
                .to_string()
                .contains("outside its captured packet clock interval"),
            "{exact:#}"
        );
    }

    #[test]
    fn a_refused_directshow_packet_names_its_failed_check() {
        assert_eq!(
            dshow_invalid_detail(
                "[in#0/dshow @ 0x1] VIDEORC_DSHOW_CLOCK_INVALID reason=wall-bracket sample_100ns=5 graph_100ns=9 wall_bracket_100ns=12000 bytes=3528"
            ),
            " (reason=wall-bracket sample_100ns=5 graph_100ns=9 wall_bracket_100ns=12000 bytes=3528)"
        );
        // A worker from before the reasons existed still stops cleanly.
        assert_eq!(dshow_invalid_detail("VIDEORC_DSHOW_CLOCK_INVALID"), "");
        let long = format!(
            "VIDEORC_DSHOW_CLOCK_INVALID reason=\u{7}{}",
            "x".repeat(400)
        );
        let detail = dshow_invalid_detail(&long);
        assert!(detail.len() <= 203 && !detail.contains('\u{7}'), "{detail}");
    }

    #[test]
    fn delivery_stamped_directshow_follows_drift_and_counts_a_lost_buffer() {
        let jitter = [3, 0, 4, 1, 3, 0, 2, 4, 1, 0];
        // 1 ms of drift per second (far beyond a sound card's) for 20 s.
        let drift: Vec<i64> = (0..1000)
            .map(|n| n / 50 + jitter[n as usize % 10])
            .collect();
        delivery_stamped_intervals(&drift, DSHOW_STAMP_JITTER, true).unwrap();
        // The device's clock 1 ms a second fast: the stamps fall behind the
        // count, and the clock follows them back without dropping a packet
        // (`DSHOW_SLEW_BACK_FRAMES`).
        let fast: Vec<i64> = (0..1000)
            .map(|n| -n / 50 + jitter[n as usize % 10])
            .collect();
        let positions = delivery_stamped_intervals(&fast, DSHOW_STAMP_JITTER, true).unwrap();
        assert!(positions.windows(2).all(|pair| pair[1] - pair[0] == 960));
        // A lost 20 ms buffer moves every later stamp: the gap goes into the
        // count instead of failing the session.
        let lost: Vec<i64> = (0..40)
            .map(|n| jitter[n % 10] + if n >= 20 { 20 } else { 0 })
            .collect();
        let positions = delivery_stamped_intervals(&lost, DSHOW_STAMP_JITTER, true).unwrap();
        let steps: Vec<i64> = positions.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(steps.iter().filter(|step| **step != 960).count(), 1);
        // On the buffer after the first late one: that one confirms the loss.
        assert!(steps[20] >= 960 + DSHOW_DROPOUT_FRAMES, "{steps:?}");
    }

    #[test]
    fn a_directshow_stall_under_the_capture_age_keeps_the_worker_running() {
        // A 245 ms capture-thread stall: past the old 100 ms age limit, under
        // the 250 ms one. The held buffers arrive a millisecond apart, so the
        // burst's PCM matches the last pre-stall anchor up to the stall plus a
        // packet behind. With a 200 ms stall allowance that is 230 ms, and the
        // burst stopped the worker ("PCM lies outside its captured packet
        // clock interval") before the age check could judge it.
        let stall_ms = 245;
        let burst: Vec<i64> = (0..40)
            .map(|n| {
                if n >= 10 {
                    (stall_ms - 19 * (n - 10)).max(0)
                } else {
                    0
                }
            })
            .collect();
        let positions = delivery_stamped_intervals(&burst, DSHOW_STAMP_JITTER, true).unwrap();
        assert!(
            positions.windows(2).all(|pair| pair[1] - pair[0] == 960),
            "a stall is not lost audio: {positions:?}"
        );
        assert!(DSHOW_STALL_ALLOWANCE > max_capture_age(CaptureProtocol::DirectShow));
    }

    #[test]
    fn delivery_stamped_directshow_counts_through_a_stall_burst() {
        // Field (idle session after a take, MP4 finalization load): the
        // capture thread stalled 40 ms, then handed over the three buffers
        // the driver held a millisecond apart. Against each buffer's own
        // slot the stamps run +43, +24, +5, then on time again. The audio
        // was never lost: the count stays contiguous, and the burst's PCM
        // (its smoothed clock up to the stall past the last pre-stall
        // anchor) still maps. Before: a 40 ms silence gap, every later
        // sample 40 ms late, and the worker stopped on the burst's third
        // buffer ("PCM lies outside its captured packet clock interval").
        let jitter = [3, 0, 4, 1, 3, 0, 2, 4, 1, 0];
        let burst: Vec<i64> = (0..30)
            .map(|n| {
                jitter[n % 10]
                    + match n {
                        10 => 40,
                        11 => 24,
                        12 => 1,
                        _ => 0,
                    }
            })
            .collect();
        let positions = delivery_stamped_intervals(&burst, DSHOW_STAMP_JITTER, true).unwrap();
        assert!(
            positions.windows(2).all(|pair| pair[1] - pair[0] == 960),
            "a stall is not lost audio: {positions:?}"
        );
    }

    #[test]
    fn a_delivery_stamped_stall_is_lost_audio_only_once_the_next_buffer_confirms_it() {
        let place = |timeline: &mut PulseTimeline, stamp: i64| {
            timeline
                .place_delivery_stamped(stamp, 960, DSHOW_DROPOUT_FRAMES)
                .unwrap()
        };
        // 40 ms late, then the held buffers a millisecond apart: counted.
        let mut timeline = PulseTimeline::default();
        place(&mut timeline, 0);
        assert_eq!(place(&mut timeline, 960 + 1_920).0, 960);
        assert_eq!(place(&mut timeline, 960 + 1_920 + 48).0, 1_920);
        assert_eq!(place(&mut timeline, 960 + 1_920 + 96).0, 2_880);
        // 40 ms late twice at the device's cadence: lost, the count jumps
        // once and the clock lands on the confirming stamp.
        let mut timeline = PulseTimeline::default();
        place(&mut timeline, 0);
        assert_eq!(place(&mut timeline, 960 + 1_920).0, 960);
        let (position, captured) = place(&mut timeline, 1_920 + 1_920);
        assert_eq!(captured, 1_920 + 1_920);
        assert!(
            (1_920 + 1_920 - 2 * PULSE_SLEW_FRAMES..=1_920 + 1_920).contains(&position),
            "{position}"
        );
        assert_eq!(place(&mut timeline, 2_880 + 1_920).0, position + 960);
    }

    /// One 20 ms (960-frame) buffer from a delivery-stamped DirectShow
    /// filter: stamped when the capture thread hands it over, less its
    /// duration (plan 046 amendment 2026-10-28). Milliseconds on the run's
    /// wall clock.
    #[derive(Debug, Clone, Copy)]
    struct Delivery {
        stamp_ms: i64,
        delivered_ms: i64,
    }

    /// A device whose buffer `k` holds audio from `20 k` ms and whose capture
    /// thread hands it over `delay(k)` ms after its end, never before the
    /// buffer ahead of it (1 ms apart at most, as the 1 ms clock stamps them).
    fn deliveries(count: usize, delay: impl Fn(usize) -> i64) -> Vec<Delivery> {
        let mut previous = i64::MIN;
        (0..count)
            .map(|k| {
                let delivered_ms = (20 * k as i64 + 20 + delay(k)).max(previous + 1);
                previous = delivered_ms;
                Delivery {
                    stamp_ms: delivered_ms - 20,
                    delivered_ms,
                }
            })
            .collect()
    }

    /// Each packet's sample position and mapped end (`None`: dropped to
    /// realign the count), and the packets the clock pulled back to their read.
    type Mapped = (Vec<Option<(i64, i64)>>, AheadClamps);

    /// [`map_deliveries_dropping`] for a run in which no packet is dropped
    /// after a stall; a packet dropped to realign the count is `None`.
    fn map_deliveries(run: &[Delivery], latency: Duration) -> Result<Mapped> {
        let (mapped, ahead) = map_deliveries_dropping(run, latency)?;
        let mapped = mapped
            .into_iter()
            .enumerate()
            .map(|(n, packet)| match packet {
                None => Ok(None),
                Some((position, Some(end))) => Ok(Some((position, end))),
                Some((_, None)) => Err(anyhow::anyhow!("packet {n} was dropped after a stall")),
            })
            .collect::<Result<_>>()?;
        Ok((mapped, ahead))
    }

    /// The sample positions of the packets that mapped, in order.
    fn positions(mapped: &[Option<(i64, i64)>]) -> Vec<i64> {
        mapped
            .iter()
            .flatten()
            .map(|(position, _)| *position)
            .collect()
    }

    /// Each packet's sample position and mapped end (`None` inside: dropped
    /// after a stall; `None` outside: dropped to realign the count), and the
    /// packets the clock pulled back to their read.
    type MappedRun = (Vec<Option<(i64, Option<i64>)>>, AheadClamps);

    /// Runs `run` through the production clock records, placement and
    /// interval mapping. Each PCM record is mapped `latency` after its
    /// buffer's callback, as the assembler reads it. Returns each packet's
    /// sample position and its mapped end (`None`: dropped after a capture
    /// stall), in µs on the run's clock, and the packets the clock had to
    /// pull back to their read.
    fn map_deliveries_dropping(run: &[Delivery], latency: Duration) -> Result<MappedRun> {
        let pair = ClockPair::sample().unwrap();
        let wall_origin_100ns = pair.wall_ns as i64 / 100;
        let mut clock = CaptureClock {
            anchors: VecDeque::new(),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        let mut timeline = PulseTimeline::default();
        let mut mapped = Vec::new();
        for (n, delivery) in run.iter().enumerate() {
            let wall_100ns = wall_origin_100ns + delivery.delivered_ms * 10_000;
            let line = format!(
                "VIDEORC_DSHOW_CLOCK version=1 sample_100ns={} graph_100ns={} wall_before_100ns={wall_100ns} wall_after_100ns={wall_100ns} bytes=3840 frames=960 rate=48000 channels=2 bits=16 format=1",
                delivery.stamp_ms * 10_000,
                delivery.delivered_ms * 10_000,
            );
            clock.push(dshow_anchor(&line, &pair)?)?;
            let Some((position, clock_pts)) =
                timeline.place_delivery_stamped(delivery.stamp_ms * 48, 960, DSHOW_DROPOUT_FRAMES)
            else {
                clock.skip_realigned(PcmDescription {
                    sequence: n as u64,
                    pts: 0,
                    frames: 960,
                })?;
                mapped.push(None);
                continue;
            };
            let now =
                pair.monotonic + Duration::from_millis(delivery.delivered_ms as u64) + latency;
            let end_us = clock
                .map_at(
                    PcmDescription {
                        sequence: n as u64,
                        pts: position,
                        frames: 960,
                    },
                    clock_pts,
                    now,
                )?
                .map(|(_, end)| {
                    if end >= pair.monotonic {
                        end.duration_since(pair.monotonic).as_micros() as i64
                    } else {
                        -(pair.monotonic.duration_since(end).as_micros() as i64)
                    }
                });
            mapped.push(Some((position, end_us)));
        }
        Ok((mapped, clock.ahead))
    }

    /// The placement alone keeps every packet's end within the stamp jitter
    /// of its read: the clock never had to pull one back.
    fn assert_mapped_near_delivery(run: &[Delivery], (mapped, ahead): &Mapped, latency_ms: i64) {
        assert_eq!(*ahead, AheadClamps::default(), "{mapped:?}");
        for (n, (delivery, packet)) in run.iter().zip(mapped).enumerate() {
            let Some((_, end_us)) = packet else {
                continue;
            };
            let read_us = (delivery.delivered_ms + latency_ms) * 1_000;
            let allowed_us = read_us + DSHOW_STAMP_JITTER.as_micros() as i64;
            assert!(
                *end_us <= allowed_us,
                "packet {n} ends {end_us} us, past its read at {read_us} us"
            );
        }
    }

    #[test]
    fn a_delivery_delay_that_holds_then_recovers_keeps_pcm_on_its_clock() {
        // #3214, the Iris Xe laptop's Cirrus Logic microphone at 1080p (GPU
        // 3D engine 94 % busy): the worker stopped with "PCM is ahead of its
        // capture clock", and the microphone was silent for 7-9 s until the
        // session opened it again. A capture thread that hands buffers over
        // 15 ms late for ten buffers stamps each of them 15 ms late: at the
        // device's cadence that is lost audio, and the count moves on. When
        // the thread catches up, every stamp sits 15 ms before the count, and
        // the clock, slewing back 1 ms a packet, mapped the next packets'
        // ends 14 ms past their callbacks: with the PCM read 1 ms after the
        // callback, past the 10 ms jitter allowance.
        let run = deliveries(150, |k| if (50..60).contains(&k) { 15 } else { 0 });
        let mapped = map_deliveries(&run, Duration::from_millis(1)).unwrap();
        assert_mapped_near_delivery(&run, &mapped, 1);
        // What a delivery stamp cannot tell apart from lost audio still costs
        // its 15 ms once, as a gap in the count; the count never runs back.
        let positions = positions(&mapped.0);
        let steps: Vec<i64> = positions.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let odd: Vec<_> = steps.iter().filter(|step| **step != 960).collect();
        assert_eq!(odd, [&(960 + 15 * 48)], "{steps:?}");
        // When the thread catches up, one packet is dropped instead, and the
        // count ends within the jitter allowance of the device's own: it no
        // longer stays 15 ms ahead of real time (#3214 test 6).
        let realigned: Vec<usize> = (0..run.len()).filter(|k| mapped.0[*k].is_none()).collect();
        assert_eq!(realigned, [60], "{mapped:?}");
        let device_count = (run.len() as i64 - 1) * 960;
        assert!(
            (positions.last().unwrap() - device_count).abs() <= DSHOW_DROPOUT_FRAMES,
            "{positions:?}"
        );
    }

    #[test]
    fn a_stall_burst_does_not_drag_the_clock_ahead_of_the_count() {
        // A 300 ms capture-thread stall whose 15 held buffers arrive a
        // millisecond apart, then the device's cadence again. Slewed 1 ms
        // toward each late stamp, the clock ended 15 ms ahead of the count
        // and the first buffers after the burst mapped past their callbacks.
        let run = deliveries(120, |k| {
            let normal = 20 * k as i64 + 20;
            if (1_000..1_300).contains(&normal) {
                1_300 - normal
            } else {
                0
            }
        });
        let mapped = map_deliveries(&run, Duration::from_millis(1)).unwrap();
        assert_mapped_near_delivery(&run, &mapped, 1);
        assert!(
            mapped.0.iter().all(Option::is_some)
                && positions(&mapped.0)
                    .windows(2)
                    .all(|pair| pair[1] - pair[0] == 960),
            "a stall is not lost audio: {mapped:?}"
        );
    }

    #[test]
    fn a_stall_longer_than_its_window_drops_the_burst_and_keeps_the_worker() {
        // #3214, a real USB microphone with the backend suspended for 2 s
        // (2026-12-20): the worker's stderr pipe filled, its capture thread
        // blocked on its own clock line, and the held buffers came out a
        // millisecond apart. Each burst packet's PCM lay further past the
        // last pre-stall anchor, and the first past the stall allowance
        // stopped the worker ("PCM lies outside its captured packet clock
        // interval (... 540000 us past its anchor ...)" here, 799645 us in
        // the run); the session reopened the microphone and lost 4 s.
        let burst = 1_000..3_000;
        let run = deliveries(250, |k| {
            let normal = 20 * k as i64 + 20;
            if burst.contains(&normal) {
                burst.end - normal
            } else {
                0
            }
        });
        let (mapped, ahead) = map_deliveries_dropping(&run, Duration::from_millis(1)).unwrap();
        // The held buffers: the stall's, and the burst's drain behind them.
        let held = |k: usize| run[k].delivered_ms > 20 * k as i64 + 20;
        assert!(
            mapped.iter().all(Option::is_some),
            "nothing realigned: {mapped:?}"
        );
        let mapped: Vec<(i64, Option<i64>)> = mapped.into_iter().flatten().collect();
        let dropped: Vec<usize> = (0..run.len()).filter(|k| mapped[*k].1.is_none()).collect();
        // Only held PCM is dropped, in one run from the first packet past the
        // window to the burst's own stamps, and well inside the limit.
        assert!(!dropped.is_empty(), "{mapped:?}");
        assert!(dropped.iter().all(|k| held(*k)), "{dropped:?}");
        assert_eq!(
            dropped.last().unwrap() - dropped[0] + 1,
            dropped.len(),
            "{dropped:?}"
        );
        assert!(dropped.len() as u64 * 960 < DSHOW_STALL_BURST_LIMIT_FRAMES);
        // A stall is still not lost audio: the count stays contiguous across
        // the dropped packets.
        assert!(
            mapped.windows(2).all(|pair| pair[1].0 - pair[0].0 == 960),
            "{mapped:?}"
        );
        // Once the burst has drained, every packet maps near its read again.
        let after: Vec<usize> = (dropped.last().unwrap() + 1..run.len())
            .filter(|k| !held(*k))
            .collect();
        assert!(after.len() > 80, "{after:?}");
        for k in after {
            let end_us = mapped[k]
                .1
                .unwrap_or_else(|| panic!("packet {k} after the burst dropped"));
            let read_us = (run[k].delivered_ms + 1) * 1_000;
            assert!(
                end_us <= read_us + DSHOW_STAMP_JITTER.as_micros() as i64,
                "packet {k} ends {end_us} us, past its read at {read_us} us"
            );
        }
        assert_eq!(ahead, AheadClamps::default(), "{mapped:?}");
    }

    #[test]
    fn a_delivery_stamped_clock_that_never_comes_back_still_stops_the_worker() {
        // The drop is for a burst. A stamp stream that stops while its PCM
        // runs on is a broken clock: it stops the worker once the run passes
        // the limit, with the window's own reason. An exact clock still stops
        // on its first packet past the window.
        let now = Instant::now();
        let clock_with = |stamp_jitter: Duration| CaptureClock {
            anchors: VecDeque::from([CaptureAnchor {
                pts_us: 0,
                captured_start: now,
                input_duration: Some(Duration::from_millis(20)),
                uncertainty: Duration::from_millis(1),
                stamp_jitter,
            }]),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        let packet = |n: u64| PcmDescription {
            sequence: n,
            pts: n as i64 * 960,
            frames: 960,
        };
        let read = now + Duration::from_secs(60);
        let mut stamped = clock_with(DSHOW_STAMP_JITTER);
        let (mut mapped, mut dropped) = (0_u64, 0_u64);
        let error = loop {
            let n = mapped + dropped;
            match stamped.map_at(packet(n), packet(n).pts, read) {
                Ok(Some(_)) => {
                    assert_eq!(dropped, 0, "packet {n} mapped after the drops began");
                    mapped += 1;
                }
                Ok(None) => dropped += 1,
                Err(error) => break error,
            }
        };
        // One packet, its jitter and the allowance: 0.52 s maps, 0.54 s not.
        assert_eq!(mapped, 27);
        assert_eq!(dropped * 960, DSHOW_STALL_BURST_LIMIT_FRAMES);
        let error = error.to_string();
        assert!(
            error.starts_with("PCM lies outside its captured packet clock interval")
                && error.ends_with("after 5000 ms of PCM dropped past it"),
            "{error}"
        );

        let error = clock_with(Duration::ZERO)
            .map_at(packet(0), packet(30).pts, read)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("PCM lies outside its captured packet clock interval")
                && !error.contains("dropped past it"),
            "{error}"
        );
    }

    #[test]
    fn a_slow_drain_after_a_stall_never_maps_pcm_into_the_future() {
        // The held buffers come out one per 16 ms after a 200 ms stall: far
        // enough apart to pass the device's cadence, so the count reads them
        // as lost audio. The stamps then fall 4 ms a buffer behind the count.
        let run = deliveries(150, |k| {
            let normal = 20 * k as i64 + 20;
            let drained = 1_200 + 16 * (k as i64 - 49);
            if k >= 49 && drained > normal {
                drained - normal
            } else {
                0
            }
        });
        let mapped = map_deliveries(&run, Duration::from_millis(1)).unwrap();
        assert_mapped_near_delivery(&run, &mapped, 1);
        // The count the drain pushed ahead comes back to the device's own.
        let positions = positions(&mapped.0);
        let device_count = (run.len() as i64 - 1) * 960;
        assert!(
            mapped.0.iter().any(Option::is_none)
                && (positions.last().unwrap() - device_count).abs() <= DSHOW_DROPOUT_FRAMES,
            "{mapped:?}"
        );
    }

    #[test]
    fn lost_buffers_still_count_as_lost_audio_beside_held_and_resynced_ones() {
        // Two of every five buffers lost for two seconds (the field bundle's
        // 40 % before the stop): every loss lands in the count, exactly.
        let lost = |k: usize| (50..150).contains(&k) && matches!(k % 5, 1 | 3);
        let run: Vec<Delivery> = deliveries(200, |_| 0)
            .into_iter()
            .enumerate()
            .filter(|(k, _)| !lost(*k))
            .map(|(_, delivery)| delivery)
            .collect();
        let mapped = map_deliveries(&run, Duration::from_millis(1)).unwrap();
        assert_mapped_near_delivery(&run, &mapped, 1);
        assert!(mapped.0.iter().all(Option::is_some), "{mapped:?}");
        let gap: i64 = positions(&mapped.0)
            .windows(2)
            .map(|pair| pair[1] - pair[0] - 960)
            .sum();
        assert_eq!(gap, (50..150).filter(|k| lost(*k)).count() as i64 * 960);
    }

    #[test]
    fn delivery_placement_counts_what_it_decided() {
        let mut timeline = PulseTimeline::default();
        let place = |timeline: &mut PulseTimeline, stamp: i64| {
            timeline.place_delivery_stamped(stamp, 960, DSHOW_DROPOUT_FRAMES)
        };
        place(&mut timeline, 0);
        place(&mut timeline, 960);
        // 20 ms late, then confirmed at the device's cadence.
        assert_eq!(place(&mut timeline, 2_880), Some((1_920, 1_920)));
        assert_eq!(place(&mut timeline, 3_840).unwrap().1, 3_840);
        // 15 ms early against the count: dropped, and the count stays.
        assert_eq!(place(&mut timeline, 4_800 - 720), None);
        // The next packet is 5 ms late: within the allowance, it takes the
        // dropped one's place, and the clock slews toward it.
        assert_eq!(
            place(&mut timeline, 5_760 - 720),
            Some((4_800, 4_800 + PULSE_SLEW_FRAMES))
        );
        // Stamps that step back past the realign limit are a clock change:
        // re-anchored on the stamp, the count going on.
        let stepped = 6_720 - DSHOW_REALIGN_LIMIT_FRAMES - 960;
        assert_eq!(place(&mut timeline, stepped), Some((5_760, stepped)));
        assert_eq!(
            timeline.delivery,
            DeliveryPlacementCounts {
                held_late: 1,
                lost: 1,
                realigned: 1,
                resynced: 1,
            }
        );
        // A first stamp 15 ms late, with no lost audio behind the count:
        // the next stamps re-anchor the clock, and nothing is dropped.
        let mut timeline = PulseTimeline::default();
        place(&mut timeline, 720);
        assert_eq!(place(&mut timeline, 960), Some((1_680, 960)));
        assert_eq!(timeline.delivery.realigned, 0);
        assert_eq!(timeline.delivery.resynced, 1);
        // A jump for lost audio that the clock slewed back has nothing left
        // to give: a later early stamp re-anchors instead of dropping.
        let mut timeline = PulseTimeline::default();
        for stamp in [0, 960, 2_880, 3_840] {
            place(&mut timeline, stamp);
        }
        assert_eq!(timeline.delivery.lost, 1);
        assert_eq!(timeline.lead, 960);
        for _ in 0..480 {
            let early = timeline.next.unwrap() + timeline.offset.unwrap() - 400;
            assert!(place(&mut timeline, early).is_some());
        }
        assert_eq!(timeline.lead, 0);
        let early = timeline.next.unwrap() + timeline.offset.unwrap() - 720;
        assert!(place(&mut timeline, early).is_some());
        assert_eq!(timeline.delivery.realigned, 0);
        assert_eq!(timeline.delivery.resynced, 1);
    }

    #[test]
    fn audio_the_worker_dropped_itself_is_never_given_back() {
        // #3214, a 2 s pause: the worker's full buffer dropped 47 packets, so
        // the count is not ahead of the device after the jump over them. A
        // stamp 15 ms early minutes later re-anchors and drops nothing.
        const LOST: i64 = 47;
        for held in [0, 720] {
            let mut timeline = PulseTimeline::default();
            let mut place = |stamp: i64, drops: i64| {
                timeline.worker_drops += drops;
                let placed = timeline.place_delivery_stamped(stamp, 960, DSHOW_DROPOUT_FRAMES);
                (placed, timeline.lead, timeline.delivery)
            };
            place(0, 0);
            place(960, 0);
            for packet in [2, 3] {
                place(
                    (packet + LOST) * 960 + held,
                    if packet == 2 { LOST } else { 0 },
                );
            }
            // Only what was handed over late on top of the loss is given back.
            let (placed, lead, counts) = place((4 + LOST) * 960 + held, 0);
            assert!(placed.is_some());
            assert_eq!((lead, counts.lost), (held, 1));
            let (placed, _, counts) = place((5 + LOST) * 960 + held - 720, 0);
            assert_eq!(placed.is_none(), held > 0);
            assert_eq!(counts.realigned, u64::from(held > 0));
        }
    }

    #[test]
    fn drops_logged_ahead_of_their_gaps_are_each_taken_from_their_own() {
        // #3214 review: the full buffer's drop lines are printed at once,
        // ahead of the packets still queued in it. Drops of several gaps, all
        // of them reported, arrive before the first gap does, some even
        // before the first packet, and none may leave a `lead`.
        let burst = |k: i64| (2..22).contains(&k) || (24..51).contains(&k);
        let steady = |k: i64| k > 2 && k % 5 < 2;
        for (lost, queued) in [
            (&burst as &dyn Fn(i64) -> bool, 60),
            (&steady, 16),
            (&steady, 1_000),
        ] {
            let mut timeline = PulseTimeline::default();
            let captured: Vec<i64> = (0..200).filter(|k| !lost(*k)).collect();
            let mut logged = 0;
            for (index, k) in captured.iter().enumerate() {
                // The newest packet captured when this one leaves the buffer.
                let newest = captured.get(index + queued).copied().unwrap_or(200);
                let drops = (0..newest).filter(|k| lost(*k)).count() as i64;
                timeline.worker_drops += drops - logged;
                logged = drops;
                assert!(
                    timeline
                        .place_delivery_stamped(k * 960, 960, DSHOW_DROPOUT_FRAMES)
                        .is_some()
                );
                assert_eq!(timeline.lead, 0, "queued {queued}, packet {k}");
            }
            assert!(timeline.delivery.lost > 0);
            assert_eq!(timeline.worker_drops, 0, "queued {queued}");
        }
    }

    #[test]
    fn a_realigned_packet_longer_than_the_lead_leaves_no_hole() {
        // Two buffers handed over late at the device's cadence, then the
        // thread catches up: a 44.1 kHz microphone's 1,024 samples 12 ms
        // late, and a 100 ms buffer 60 ms late. The packet dropped to pull
        // the count back is longer than the jump; the rest is not lost audio.
        for (frames, hold) in [(1_115_i64, 576_i64), (4_800, 2_880)] {
            let mut timeline = PulseTimeline::default();
            let mut placed = Vec::new();
            for k in 0..40_i64 {
                let late = if (10..12).contains(&k) { hold } else { 0 };
                placed.push(timeline.place_delivery_stamped(
                    k * frames + late,
                    frames as usize,
                    DSHOW_DROPOUT_FRAMES,
                ));
            }
            let dropped: Vec<usize> = (0..40).filter(|k| placed[*k].is_none()).collect();
            assert_eq!(dropped, [12], "{frames}: {placed:?}");
            assert_eq!(timeline.delivery.lost, 1, "{frames}: {placed:?}");
            let after: Vec<(i64, i64)> = placed[13..].iter().flatten().copied().collect();
            assert!(
                after.windows(2).all(|pair| pair[1].0 - pair[0].0 == frames),
                "{frames}: {after:?}"
            );
            // Each packet still maps to its own stamp.
            assert_eq!(after[0].1, 13 * frames);
        }
    }

    #[test]
    fn a_realigned_packet_uses_its_sequence_and_leaves_the_count() {
        let now = Instant::now();
        let mut clock = CaptureClock {
            anchors: VecDeque::from([CaptureAnchor {
                pts_us: 0,
                captured_start: now,
                input_duration: Some(Duration::from_millis(20)),
                uncertainty: Duration::from_millis(1),
                stamp_jitter: DSHOW_STAMP_JITTER,
            }]),
            last_sequence: None,
            first_pts: None,
            last_end_pts: None,
            ahead: AheadClamps::default(),
            stall_run_frames: 0,
        };
        let packet = |sequence: u64, pts: i64| PcmDescription {
            sequence,
            pts,
            frames: 960,
        };
        // Nothing to realign before the first packet maps.
        assert!(clock.skip_realigned(packet(0, 0)).is_err());
        let read = now + Duration::from_secs(1);
        clock.map_at(packet(0, 0), 0, read).unwrap().unwrap();
        clock.skip_realigned(packet(1, 99_999)).unwrap();
        // The next packet starts where the dropped one would have.
        let (start_us, _) = clock.map_at(packet(2, 960), 960, read).unwrap().unwrap();
        assert_eq!(start_us, 20_000);
        assert!(clock.skip_realigned(packet(4, 0)).is_err());
    }

    #[test]
    fn the_granted_buffer_count_is_logged_and_never_stops_the_worker() {
        // #3214: the worker says what the capture filter settled on, before
        // the first packet. It is a record, not a diagnostic for the tail.
        let line = "[dshow @ 0x1] VIDEORC_DSHOW_BUFFERS count=16 bytes=3528";
        let records = metadata_records(line);
        assert_eq!(records, ["VIDEORC_DSHOW_BUFFERS count=16 bytes=3528"]);
        assert_eq!(integer(&records[0], "count=").unwrap(), 16);
        assert_eq!(stderr_line_failure(line), None);
        let mut tail = WorkerStderrTail::new(Vec::new());
        tail.push(line);
        assert_eq!(tail.render(), None);

        let (meta_tx, meta_rx) = mpsc::channel();
        for record in [records[0].as_str(), "VIDEORC_DSHOW_BUFFERS count=?"] {
            meta_tx.send(record.to_string()).unwrap();
        }
        drop(meta_tx);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        drop(raw_tx);
        let (out_tx, _out_rx) = mpsc::sync_channel(1);
        let error = assemble_pcm(
            CaptureProtocol::DirectShow,
            pair(Instant::now()),
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &AudioCaptureStats::default(),
        )
        .unwrap_err();
        // Both records passed; only the closed channel ended it.
        assert!(
            error
                .to_string()
                .contains("stopped producing timestamped PCM"),
            "{error}"
        );
    }

    #[test]
    fn a_full_worker_rtbuffer_is_counted_and_never_stops_the_worker() {
        // FFmpeg 8.1's DirectShow callback, its real-time buffer full (#3214).
        let line = "2026-12-21 13:45:05.605 [dshow @ 000001eb148234c0] real-time buffer [Digital Microphone (2- Cirrus Logic High Definition Audio)] [audio input] too full or near too full (75% of size: 65536 [rtbufsize parameter])! frame dropped!";
        assert_eq!(metadata_records(line), [WORKER_RTBUFFER_DROP]);
        assert_eq!(stderr_line_failure(line), None);
        let mut diagnostics = CaptureDiagnostics::default();
        assert!(diagnostics.worker_note(WORKER_RTBUFFER_DROP));
        assert!(!diagnostics.worker_note(&metadata()));
        assert_eq!(diagnostics.worker_rtbuffer_dropped_packets, 1);
        // It lands between two log calls of another record: that record is
        // kept, and takes nothing from the line.
        let audio = pcm(7, 3_360, 480);
        let clock = "VIDEORC_DSHOW_CLOCK version=1 sample_100ns=0";
        for (combined, kept) in [
            (format!("{audio} {line}"), "ashowinfo"),
            (format!("{line} {audio}"), "ashowinfo"),
            (format!("{clock} {line}"), "VIDEORC_DSHOW_CLOCK"),
        ] {
            let records = metadata_records(&combined);
            assert_eq!(records.len(), 2, "{records:?}");
            assert!(records.iter().any(|record| record == WORKER_RTBUFFER_DROP));
            let record = records
                .iter()
                .find(|record| record.starts_with(kept))
                .unwrap_or_else(|| panic!("{kept} was lost: {records:?}"));
            assert!(!record.contains("Cirrus"), "{record}");
            if kept == "ashowinfo" {
                let packet = parse_pcm_description(record).unwrap();
                assert_eq!((packet.sequence, packet.frames), (7, 480));
            }
        }
        // The assembler counts the record and keeps going.
        let (meta_tx, meta_rx) = mpsc::channel();
        meta_tx.send(metadata()).unwrap();
        meta_tx.send(WORKER_RTBUFFER_DROP.to_string()).unwrap();
        meta_tx.send(pcm(0, 0, 480)).unwrap();
        drop(meta_tx);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        let bytes: Vec<u8> = (0..960).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        raw_tx.try_send(&bytes).unwrap();
        drop(raw_tx);
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let stats = AudioCaptureStats::default();
        let result = assemble_pcm(
            CaptureProtocol::AvFoundation,
            pair(Instant::now()),
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("stopped producing timestamped PCM")
        );
        assert_eq!(out_rx.try_iter().count(), 1);
    }

    #[test]
    fn a_delivery_stamped_packet_ahead_of_its_read_ends_now_and_an_exact_one_still_stops() {
        let now = Instant::now();
        for (stamp_jitter, kept) in [(DSHOW_STAMP_JITTER, true), (Duration::ZERO, false)] {
            let mut clock = CaptureClock {
                anchors: VecDeque::from([CaptureAnchor {
                    pts_us: 0,
                    // 30 ms past the read, beyond the 12 ms uncertainty.
                    captured_start: now + Duration::from_millis(10),
                    input_duration: Some(Duration::from_millis(20)),
                    uncertainty: Duration::from_millis(2) + stamp_jitter,
                    stamp_jitter,
                }]),
                last_sequence: None,
                first_pts: None,
                last_end_pts: None,
                ahead: AheadClamps::default(),
                stall_run_frames: 0,
            };
            let result = clock.interval(
                PcmDescription {
                    sequence: 0,
                    pts: 0,
                    frames: 960,
                },
                now,
            );
            if kept {
                assert_eq!(result.unwrap(), (0, now));
                assert_eq!(clock.ahead.packets, 1);
                assert_eq!(clock.ahead.max, Duration::from_millis(30));
            } else {
                let error = result.unwrap_err();
                assert!(error.to_string().contains("ahead of its capture clock"));
            }
        }
    }

    #[test]
    fn a_directshow_packet_over_one_second_is_still_refused() {
        let pair = ClockPair::sample().unwrap();
        assert!(
            dshow_anchor(
                &dshow_clock_line(&pair, 0, 48_000, Duration::from_secs(1)),
                &pair
            )
            .is_ok()
        );
        assert!(
            dshow_anchor(
                &dshow_clock_line(&pair, 0, 48_001, Duration::from_secs(1)),
                &pair
            )
            .is_err()
        );
    }

    #[test]
    fn stale_capture_metadata_never_becomes_ready_pcm_even_with_fresh_pipe_arrival() {
        let bytes: Vec<u8> = (0..960).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        let (_, frames, stats) = assembled(
            vec![bytes],
            pcm(0, 0, 480),
            metadata(),
            Instant::now() - Duration::from_secs(1),
        );
        assert!(frames.is_empty());
        assert_eq!(stats.captured_frames(), 0);
        assert_eq!(stats.dropped_frames(), 480);
    }

    #[test]
    fn worker_command_is_capture_only_and_preserves_source_clock() {
        let command = capture_command("ffmpeg", "6465736b", CaptureProtocol::AvFoundation);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|pair| pair == ["-i", "none:none"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-videorc_audio_uid", "6465736b"])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-videorc_audio_clock", "1"])
        );
        assert!(args.contains(&"-copyts".into()));
        assert!(
            args.contains(
                &"aresample=48000:async=0,aformat=sample_fmts=flt:channel_layouts=stereo,ashowinfo"
                    .into()
            )
        );
        assert_eq!(args.last().unwrap(), "pipe:1");
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("volume") || arg.contains("rtmp") || arg.contains("amix"))
        );
    }

    #[test]
    fn pulse_command_opens_the_source_with_wall_clock_timestamps() {
        // Release test 147, plan 0001: a Linux microphone joins the session
        // bus through this worker instead of FFmpeg's direct output input.
        let command = capture_command(
            "ffmpeg",
            "alsa_input.pci-0000_02_00.3.HiFi__Mic__source",
            CaptureProtocol::Pulse,
        );
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|pair| pair == ["-f", "pulse"]));
        assert!(args.windows(2).any(|pair| pair == ["-wallclock", "1"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-fragment_size", "1920"])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-i", "alsa_input.pci-0000_02_00.3.HiFi__Mic__source"])
        );
        assert!(args.contains(&"-copyts".into()));
        assert!(!args.iter().any(|arg| arg.contains("videorc_audio")));
        assert_eq!(args.last().unwrap(), "pipe:1");
        // Retest 154 (C4): pinned to the chosen source, never the default.
        let pulse_prop = command
            .get_envs()
            .find(|(key, _)| *key == "PULSE_PROP")
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned());
        assert_eq!(
            pulse_prop.as_deref(),
            Some("node.dont-fallback=true node.dont-move=true")
        );
    }

    #[test]
    fn non_pulse_capture_commands_carry_no_pulse_stream_properties() {
        for protocol in [CaptureProtocol::AvFoundation, CaptureProtocol::DirectShow] {
            let command = capture_command("ffmpeg", "6465736b", protocol);
            assert!(!command.get_envs().any(|(key, _)| key == "PULSE_PROP"));
        }
    }

    #[test]
    fn an_unplugged_pulse_source_is_refused_as_not_in_inventory() {
        // Retest 154 (C4): the session then records silence instead of the
        // direct Pulse input, which would also open nothing else now.
        let listed = crate::linux_pulse_audio::parse_pulse_sources(
            "Auto-detected sources for pulse:\n* alsa_input.builtin [Internal Microphone] (none)\n  usb_mic [USB Mic] (none)\n",
        );
        assert!(ensure_pulse_source_present(Some(&listed), "usb_mic").is_ok());
        let error = ensure_pulse_source_present(Some(&listed[..1]), "usb_mic").unwrap_err();
        assert_eq!(
            worker_start_failure_kind(&error),
            Some(WorkerStartFailureKind::DeviceNotInInventory)
        );
        assert!(error.to_string().contains("\"usb_mic\" is not connected"));
        // An unreadable listing says nothing about the device: it still opens.
        assert!(ensure_pulse_source_present(None, "usb_mic").is_ok());
    }

    #[test]
    fn a_pulse_record_anchors_its_counted_position_at_its_own_stamp() {
        let now = Instant::now();
        // The pair maps wall 1.000 s to `now`; a packet stamped 20 ms earlier
        // (1/48000 s) started 20 ms before `now`, whatever position it got.
        let anchor = pulse_anchor(47_000, 47_040, 480, &pair(now)).unwrap();
        assert_eq!(anchor.pts_us, 979_166);
        assert_eq!(anchor.captured_start, now - Duration::from_millis(20));
        assert_eq!(anchor.input_duration, Some(Duration::from_millis(10)));
        assert_eq!(anchor.uncertainty, PULSE_CLOCK_UNCERTAINTY);
    }

    #[test]
    fn a_pulse_stamp_never_puts_its_packet_past_its_arrival() {
        // The pair maps wall 1.000 s to `now`: a 10 ms packet arriving then
        // can start no later than 0.990 s.
        let now = Instant::now();
        assert_eq!(latest_pulse_stamp(&pair(now), now, 480), 47_520);
        assert_eq!(
            latest_pulse_stamp(&pair(now), now + Duration::from_millis(5), 480),
            47_760
        );
        // Retest 151: after an overrun the demuxer stamped packets ~17 ms past
        // their arrival for a while (ends 27.4 ms past it, beyond the 20 ms
        // `PULSE_CLOCK_UNCERTAINTY`). Clamped, the capture clock follows the
        // arrivals instead: no packet ends after it arrived, so `CaptureClock`
        // keeps the worker (and the microphone) running.
        let future = 835_i64;
        assert!(
            Duration::from_secs_f64((future + 480) as f64 / 48_000.0) > PULSE_CLOCK_UNCERTAINTY
        );
        let mut timeline = PulseTimeline::default();
        let mut worst_end_past_arrival = i64::MIN;
        for index in 0..200_i64 {
            let arrival = 100_000 + index * 480;
            let stamp = arrival + future;
            let (position, captured) =
                timeline.place(stamp.min(latest_pulse_stamp_at(arrival, 480)), 480);
            assert_eq!(position, 100_000 - 480 + index * 480);
            worst_end_past_arrival = worst_end_past_arrival.max(captured + 480 - arrival);
        }
        assert!(worst_end_past_arrival <= 0, "{worst_end_past_arrival}");
        // On-time stamps are untouched.
        assert_eq!(47_000_i64.min(latest_pulse_stamp_at(47_520, 480)), 47_000);
    }

    #[test]
    fn pulse_samples_count_through_stamp_jitter_and_jump_only_on_a_dropout() {
        // Release test 147: on ogre the second packet was stamped 85 samples
        // before the first one ended and the worker stopped as "regressed".
        let mut timeline = PulseTimeline::default();
        assert_eq!(timeline.place(1_000, 480), (1_000, 1_000));
        let (position, captured) = timeline.place(1_395, 480);
        assert_eq!(position, 1_480);
        assert_eq!(
            captured,
            1_480 - 48,
            "the clock slews toward the early stamp"
        );
        let (position, captured) = timeline.place(1_987, 480);
        assert_eq!(position, 1_960);
        assert!(captured > 1_480 - 48 + 480 - 48 && captured <= 1_987);
        // Over 20 ms past the count: audio was lost, both jump.
        let mut timeline = PulseTimeline::default();
        timeline.place(0, 480);
        assert_eq!(timeline.place(480 + 961, 480), (1_441, 1_441));
    }

    #[test]
    #[allow(clippy::identity_op)] // spells out the 200 ppm term, which rounds to zero
    fn pulse_capture_clock_stays_continuous_through_stalls_and_follows_drift() {
        // Under encode load the stamps jumped by more than 10 ms and the
        // worker stopped as "discontinuous". Adjacent capture instants must
        // stay within 1 ms of the 10 ms the samples say, and increasing.
        let mut timeline = PulseTimeline::default();
        let mut previous: Option<i64> = None;
        let mut stamp = 0_i64;
        for packet in 0..2_000_i64 {
            // A sound card 200 ppm slow against the wall clock, plus a
            // 15 ms stall every 100 packets that the next ones catch up.
            let drift = 480 * 200 / 1_000_000;
            stamp += 480 + drift + 1;
            let late = if packet % 100 == 50 { 720 } else { 0 };
            let (_, captured) = timeline.place(stamp + late, 480);
            if let Some(previous) = previous {
                let delta = captured - previous;
                assert!(delta > 0, "packet {packet}: the clock regressed");
                assert!(
                    (delta - 480).abs() <= PULSE_SLEW_FRAMES,
                    "packet {packet}: {delta}"
                );
            }
            previous = Some(captured);
        }
        // Drift is followed: the clock ends within a millisecond of the stamps.
        assert!((stamp - previous.unwrap()).abs() <= PULSE_SLEW_FRAMES);
    }

    #[test]
    fn pulse_pcm_assembles_from_its_own_timestamps_and_avf_refuses_it() {
        let clock = ClockPair::sample().unwrap();
        let wall_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64;
        // Three 10 ms packets from 50 ms ago, stamped with the jitter seen on
        // ogre: the second 85 samples early, the third 27 samples late.
        let first_pts = i64::try_from(i128::from(wall_us - 50_000) * 48_000 / 1_000_000).unwrap();
        let records = vec![
            pcm(0, first_pts, 480),
            pcm(1, first_pts + 480 - 85, 480),
            pcm(2, first_pts + 960 + 27, 480),
        ];
        let bytes: Vec<u8> = (0..2880).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        let run = |protocol: CaptureProtocol, pair: ClockPair| {
            let (meta_tx, meta_rx) = mpsc::channel();
            for record in &records {
                meta_tx.send(record.clone()).unwrap();
            }
            drop(meta_tx);
            let (raw_tx, raw_rx) = raw_pcm_queue();
            raw_tx.try_send(&bytes).unwrap();
            drop(raw_tx);
            let (out_tx, out_rx) = mpsc::sync_channel(4);
            let stats = Arc::new(AudioCaptureStats::default());
            let result = assemble_pcm(
                protocol,
                pair,
                meta_rx,
                raw_rx,
                out_tx,
                &AtomicBool::new(false),
                &stats,
            );
            (result, out_rx.try_iter().collect::<Vec<_>>())
        };
        let (result, frames) = run(CaptureProtocol::Pulse, clock);
        assert!(
            result.as_ref().map_or_else(
                |error| error.to_string().contains("stopped producing"),
                |_| true
            ),
            "{result:?}"
        );
        assert_eq!(frames.len(), 3);
        // Counted contiguously through the jitter.
        assert_eq!(frames[0].timestamp_micros, 0);
        assert_eq!(frames[1].timestamp_micros, 10_000);
        assert_eq!(frames[2].timestamp_micros, 20_000);
        // Each packet keeps its own measured capture instant.
        assert!(frames[1].captured_at < frames[2].captured_at);
        assert_eq!(frames[0].samples, vec![0.25; 960]);
        // A protocol that expects separate clock records has no anchor here.
        let (result, frames) = run(CaptureProtocol::AvFoundation, ClockPair::sample().unwrap());
        assert!(result.unwrap_err().to_string().contains("anchor"));
        assert!(frames.is_empty());
    }

    /// Time for `assemble_pcm_with` that moves only while the assembler polls
    /// for PCM, one poll at a time. The scripted PCM arrives once the clock is
    /// `pcm_at` past `start`, so a packet's PCM trails its record by exactly
    /// that, however busy the host is.
    struct ScriptedTime {
        start: Instant,
        now: std::cell::Cell<Instant>,
        pcm_at: Duration,
        pcm: std::cell::RefCell<Option<Vec<u8>>>,
    }

    impl CaptureTime for ScriptedTime {
        fn now(&self) -> Instant {
            self.now.get()
        }
        fn wall_now(&self) -> Option<(Instant, i128)> {
            // Matches `pair(start)`: the wall clock never steps.
            let now = self.now.get();
            Some((
                now,
                1_000_000_000 + now.duration_since(self.start).as_nanos() as i128,
            ))
        }
        fn recv_pcm(
            &self,
            _raw: &RawPcmReceiver,
            poll: Duration,
        ) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
            if self.now.get().duration_since(self.start) >= self.pcm_at
                && let Some(bytes) = self.pcm.borrow_mut().take()
            {
                return Ok(bytes);
            }
            self.now.set(self.now.get() + poll);
            Err(mpsc::RecvTimeoutError::Timeout)
        }
        fn try_recv_pcm(&self, _raw: &RawPcmReceiver) -> Result<Vec<u8>, mpsc::TryRecvError> {
            if self.now.get().duration_since(self.start) >= self.pcm_at
                && let Some(bytes) = self.pcm.borrow_mut().take()
            {
                return Ok(bytes);
            }
            Err(mpsc::TryRecvError::Empty)
        }
    }

    /// [`steady_pulse_microphone`]'s time: packet `n` is all there at
    /// `arrivals[n]`, and only reading it moves the clock.
    struct ArrivalTime<'a> {
        start: Instant,
        now: std::cell::Cell<Instant>,
        arrivals: std::cell::RefCell<VecDeque<Instant>>,
        stats: &'a AudioCaptureStats,
        /// The age the worker told by the time it asked for each packet.
        told: std::cell::RefCell<Vec<Duration>>,
    }

    impl CaptureTime for ArrivalTime<'_> {
        fn now(&self) -> Instant {
            self.now.get()
        }
        fn wall_now(&self) -> Option<(Instant, i128)> {
            let now = self.now.get();
            Some((
                now,
                1_000_000_000 + now.duration_since(self.start).as_nanos() as i128,
            ))
        }
        fn recv_pcm(
            &self,
            _raw: &RawPcmReceiver,
            _poll: Duration,
        ) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
            self.told.borrow_mut().push(self.stats.hand_over_age());
            let arrival = self.arrivals.borrow_mut().pop_front();
            let arrival = arrival.ok_or(mpsc::RecvTimeoutError::Disconnected)?;
            self.now.set(arrival);
            Ok((0..960).flat_map(|_| 0.25f32.to_le_bytes()).collect())
        }
        fn try_recv_pcm(&self, _raw: &RawPcmReceiver) -> Result<Vec<u8>, mpsc::TryRecvError> {
            Err(mpsc::TryRecvError::Empty)
        }
    }

    /// What a Linux microphone hands to the session: 10 ms packets, one each
    /// 10 ms, that PulseAudio says are `latency_ms(n)` old when they arrive.
    /// Each frame comes with when it arrived and the age the worker had told.
    pub(crate) fn steady_pulse_microphone(
        start: Instant,
        packets: u64,
        latency_ms: impl Fn(u64) -> u64,
    ) -> (Vec<(Instant, AudioFrame, Duration)>, AudioCaptureStats) {
        // The wall clock reads 1 s at `start`; the first packet comes a
        // second later.
        let due_ms = |n: u64| 1_000 + (n + 1) * 10 + latency_ms(n) - latency_ms(0);
        // One held up holds up those behind it.
        let arrivals: Vec<Instant> = (0..packets)
            .scan(0, |last, n| {
                *last = due_ms(n).max(*last);
                Some(start + Duration::from_millis(*last))
            })
            .collect();
        let (meta_tx, meta_rx) = mpsc::channel();
        for n in 0..packets {
            let captured_ms = 1_000 + due_ms(n) - latency_ms(n) - 10;
            meta_tx.send(pcm(n, captured_ms as i64 * 48, 480)).unwrap();
        }
        drop(meta_tx);
        let stats = AudioCaptureStats::default();
        let time = ArrivalTime {
            stats: &stats,
            told: Default::default(),
            start,
            now: std::cell::Cell::new(start + Duration::from_millis(1_000)),
            arrivals: std::cell::RefCell::new(arrivals.iter().copied().collect()),
        };
        let (_raw_tx, raw_rx) = raw_pcm_queue();
        let (out_tx, out_rx) = mpsc::sync_channel(packets as usize);
        let result = assemble_pcm_with(
            &time,
            CaptureProtocol::Pulse,
            pair(start),
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        let ended = result.unwrap_err().to_string();
        assert!(ended.contains("stopped producing"), "{ended}");
        // Told before packet `n` is handed over: read when `n + 1` is asked for.
        let told = time.told.take();
        let frames = out_rx
            .try_iter()
            .map(|frame| {
                let n = frame.timestamp_micros as usize / 10_000;
                let age = told.get(n + 1).copied();
                (arrivals[n], frame, age.unwrap_or(stats.hand_over_age()))
            })
            .collect();
        (frames, stats)
    }

    #[test]
    fn a_steady_pulse_latency_is_told_apart_from_a_busy_computer() {
        let age_ms = |latency_ms: &dyn Fn(u64) -> u64| {
            let (_, stats) = steady_pulse_microphone(Instant::now(), 300, latency_ms);
            stats.hand_over_age().as_millis()
        };
        assert_eq!(age_ms(&|_| 20), 30);
        assert_eq!(age_ms(&|_| 200), 210);
        // Uneven, but always slow: the oldest packet has to fit.
        assert_eq!(age_ms(&|n| 160 + n % 4 * 10), 200);
        // A busy start, and a busy stretch later on, are not the microphone.
        assert_eq!(age_ms(&|n| if n < 40 { 200 } else { 20 }), 30);
        assert_eq!(age_ms(&|n| if n % 30 < 10 { 200 } else { 20 }), 0);
        assert_eq!(
            age_ms(&|n| if (100..200).contains(&n) { 200 } else { 20 }),
            30
        );
        // Not believed.
        assert_eq!(age_ms(&|_| 1_500), 0);
    }

    #[test]
    fn a_pulse_age_near_the_limit_is_found_whatever_came_before_it() {
        let ms = Duration::from_millis;
        // The packet that settles it and the age, for packets of `length_ms`.
        let found = |length_ms: u64, age_ms: &dyn Fn(u32) -> u64| {
            let mut steady = SteadyAge::default();
            (1..=300_u32).find_map(|n| {
                let age = steady.observe(ms(age_ms(n)), ms(length_ms))?;
                Some((n, age.as_millis()))
            })
        };
        assert_eq!(found(10, &|_| 480), Some((60, 480)));
        // One packet past the limit, or a start there, only delays it.
        let one_late = |n| if n == 20 { 505 } else { 480 };
        assert_eq!(found(10, &one_late), Some((70, 480)));
        let late_start = |n| if n <= 30 { 515 } else { 480 };
        assert_eq!(found(10, &late_start), Some((80, 480)));
        assert_eq!(found(10, &|_| 510), None);
        // Longer packets take the same time, not the same number.
        assert_eq!(found(20, &|_| 210), Some((30, 210)));
        assert_eq!(found(100, &|_| 300), Some((6, 300)));
    }

    #[test]
    fn a_pulse_age_goes_down_once_the_packets_are_younger_for_a_while() {
        let ms = Duration::from_millis;
        // What is told after the first even half second at 210 ms, and when.
        let told = |age_ms: &dyn Fn(u32) -> u64| -> Vec<(u32, u128)> {
            let mut steady = SteadyAge::default();
            for _ in 0..60 {
                steady.observe(ms(210), ms(10));
            }
            assert_eq!(steady.found, Some(ms(210)));
            (1..=3_000)
                .filter_map(|n| {
                    let told = steady.observe(ms(age_ms(n)), ms(10))?;
                    Some((n, told.as_millis()))
                })
                .collect()
        };
        assert_eq!(told(&|_| 30), [(500, 30)], "down, once");
        // A few late packets are a hiccup.
        assert_eq!(told(&|n| if n % 100 == 0 { 210 } else { 30 }), [(500, 30)]);
        // A slow microphone stays one, also when it wavers.
        assert_eq!(told(&|_| 210), []);
        assert_eq!(told(&|n| 171 + u64::from(n % 5) * 10), []);
        assert_eq!(told(&|n| if n % 20 == 0 { 210 } else { 30 }), []);
        // Shorter than 5 s is not enough.
        assert_eq!(told(&|n| if n % 500 < 450 { 30 } else { 210 }), []);
        // Never up again.
        let late = |n| if n <= 500 { 30 } else { 210 };
        assert_eq!(told(&late), [(500, 30)]);
    }

    #[test]
    fn a_stale_pulse_packet_is_judged_by_the_microphone_it_comes_from() {
        let mut steady = SteadyAge::default();
        assert_eq!(
            steady.stale_after(CaptureProtocol::Pulse),
            BUS_DEADLINE_MAX_CAPTURE_AGE
        );
        for _ in 0..200 {
            steady.observe(Duration::from_millis(30), Duration::from_millis(10));
        }
        assert_eq!(
            steady.stale_after(CaptureProtocol::Pulse),
            BUS_DEADLINE_MAX_CAPTURE_AGE
        );
        let mut slow = SteadyAge::default();
        let found: Vec<_> = (0..200)
            .filter_map(|_| slow.observe(Duration::from_millis(400), Duration::from_millis(10)))
            .collect();
        assert_eq!(found, [Duration::from_millis(400)], "found once");
        assert_eq!(
            slow.stale_after(CaptureProtocol::Pulse),
            Duration::from_millis(500)
        );
    }

    /// Runs `assemble_pcm_with` on `ScriptedTime`: the records are read at
    /// `start`, their PCM (one 480-frame packet) lands `pcm_at` later. Returns
    /// the result, the frames sent on, and the frames dropped as stale.
    fn run_scripted(
        protocol: CaptureProtocol,
        records: Vec<String>,
        pcm_at: Duration,
    ) -> (Result<()>, Vec<AudioFrame>, u64) {
        let bytes: Vec<u8> = (0..960).flat_map(|_| 0.25f32.to_le_bytes()).collect();
        let start = Instant::now();
        let time = ScriptedTime {
            start,
            now: std::cell::Cell::new(start),
            pcm_at,
            pcm: std::cell::RefCell::new(Some(bytes)),
        };
        let (meta_tx, meta_rx) = mpsc::channel();
        for record in records {
            meta_tx.send(record).unwrap();
        }
        drop(meta_tx);
        // Held open: only the scripted clock delivers PCM.
        let (_raw_tx, raw_rx) = raw_pcm_queue();
        let (out_tx, out_rx) = mpsc::sync_channel(4);
        let stats = AudioCaptureStats::default();
        let result = assemble_pcm_with(
            &time,
            protocol,
            pair(start),
            meta_rx,
            raw_rx,
            out_tx,
            &AtomicBool::new(false),
            &stats,
        );
        (
            result,
            out_rx.try_iter().collect::<Vec<_>>(),
            stats.dropped_frames(),
        )
    }

    #[test]
    fn pulse_pcm_may_trail_its_record_within_the_pulse_age_budget() {
        // The record is read at `start`; its PCM lands `pcm_at` later on the
        // scripted clock (a real sleep raced the budget on loaded runners).
        let run = |protocol, records, pcm_at| {
            let (result, frames, _) = run_scripted(protocol, records, pcm_at);
            (result, frames)
        };
        // `pair(start)` reads wall 1 s at `start`: 47_520 / 48 kHz = 0.99 s,
        // so the packet was captured 10 ms before its record was read.
        let pulse_record = || vec![pcm(0, 47_520, 480)];

        // 130 ms: past the 100 ms that stopped the Linux worker under load,
        // inside Pulse's 250 ms budget. The packet goes out; the worker then
        // ends only because the test's record stream does.
        let (result, frames) = run(
            CaptureProtocol::Pulse,
            pulse_record(),
            Duration::from_millis(130),
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("stopped producing"),
            "{result:?}"
        );
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].samples, vec![0.25; 960]);

        // Past the 250 ms budget, Pulse refuses too.
        let (result, frames) = run(
            CaptureProtocol::Pulse,
            pulse_record(),
            Duration::from_millis(260),
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("did not match its timestamp metadata within 250ms"),
            "{result:?}"
        );
        assert!(frames.is_empty());

        // macOS keeps its 100 ms match budget: the same 130 ms trail is
        // refused.
        let (result, frames) = run(
            CaptureProtocol::AvFoundation,
            vec![metadata(), pcm(0, 0, 480)],
            Duration::from_millis(130),
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("did not match its timestamp metadata within 100ms"),
            "{result:?}"
        );
        assert!(frames.is_empty());
    }

    #[test]
    fn pcm_that_lands_after_the_last_poll_before_the_deadline_is_not_refused() {
        // Pulse's deadline is 250 ms after the record. The poll from 245 ms
        // comes back empty, and the PCM lands at 248 ms, before the matcher
        // judges the deadline at 250 ms: in the app, a matcher thread off the
        // CPU between its receive and its deadline check. That PCM came in
        // time, so the matcher takes it rather than stopping the capture with
        // "did not match". The packet is then near Pulse's 250 ms age limit,
        // so it goes out or is dropped as stale; either way the worker reads
        // on, and ends only because the test's records do.
        let pulse_record = vec![pcm(0, 47_520, 480)];
        let (result, frames, dropped) = run_scripted(
            CaptureProtocol::Pulse,
            pulse_record.clone(),
            Duration::from_millis(248),
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("stopped producing"),
            "{result:?}"
        );
        assert_eq!(
            frames.len() as u64 * 480 + dropped,
            480,
            "the packet was taken"
        );

        // PCM that lands after the deadline is still refused.
        let (result, frames, dropped) = run_scripted(
            CaptureProtocol::Pulse,
            pulse_record,
            Duration::from_millis(251),
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("did not match its timestamp metadata within 250ms"),
            "{result:?}"
        );
        assert!(frames.is_empty());
        assert_eq!(dropped, 0);
    }

    #[test]
    fn raw_pcm_queue_budgets_by_bytes_not_small_read_count() {
        assert_eq!(RAW_PCM_QUEUE_MAX_BYTES, 1_920_000);
        let (sender, receiver) = raw_pcm_queue();
        let pulse_read = [0u8; 3840];
        let mut expected = Vec::new();
        // 200 reads is 2.0 s, past the old 64-read (~640 ms) cap.
        for index in 0..200 {
            let mut chunk = pulse_read;
            chunk[..2].copy_from_slice(&u16::try_from(index).unwrap().to_le_bytes());
            sender.try_send(&chunk).unwrap();
            expected.extend_from_slice(&chunk);
        }
        assert!(expected.len() > 64 * pulse_read.len());
        let mut index = 200u16;
        while expected.len() + pulse_read.len() <= RAW_PCM_QUEUE_MAX_BYTES {
            let mut chunk = pulse_read;
            chunk[..2].copy_from_slice(&index.to_le_bytes());
            sender.try_send(&chunk).unwrap();
            expected.extend_from_slice(&chunk);
            index += 1;
        }
        assert_eq!(expected.len(), RAW_PCM_QUEUE_MAX_BYTES);
        assert_eq!(sender.try_send(&[0xFF]), Err(RawPcmSendError::Full));

        let mut got = Vec::new();
        while let Ok(bytes) = receiver.try_recv() {
            got.extend(bytes);
        }
        assert_eq!(got, expected);

        drop(receiver);
        assert_eq!(sender.try_send(&[0xFF]), Err(RawPcmSendError::Disconnected));
    }

    /// Capture clock pinned to one sample, so a stalled assembler ages packets
    /// against that instant rather than against whenever the thread is run.
    struct FrozenTime {
        now: Instant,
        wall_ns: i128,
    }

    impl CaptureTime for FrozenTime {
        fn now(&self) -> Instant {
            self.now
        }
        fn wall_now(&self) -> Option<(Instant, i128)> {
            Some((self.now, self.wall_ns))
        }
        fn recv_pcm(
            &self,
            raw: &RawPcmReceiver,
            poll: Duration,
        ) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
            raw.recv_timeout(poll)
        }
        fn try_recv_pcm(&self, raw: &RawPcmReceiver) -> Result<Vec<u8>, mpsc::TryRecvError> {
            raw.try_recv()
        }
    }

    #[test]
    fn pulse_assembler_recovers_from_a_multi_second_stall_without_killing_the_worker() {
        // 120 Pulse packets (1.2 s) sit in the queues while the assembler is
        // not running, the stall that used to overflow a 64-read PCM queue.
        // When it wakes, packets whose end is older than 250 ms are dropped
        // and the fresh tail is delivered. Neither path is a worker error.
        let clock = ClockPair::sample().unwrap();
        let packets = 120usize;
        let packet_frames = 480usize;
        let packet = vec![0u8; packet_frames * 8];
        assert!(packets * packet.len() < RAW_PCM_QUEUE_MAX_BYTES);
        assert!(packets > 64);
        let origin_ns = clock.wall_ns - 1_200_000_000;
        let stamp = |index: usize| -> i64 {
            let start_ns = origin_ns + 10_000_000 * i128::from(u32::try_from(index).unwrap());
            i64::try_from(start_ns * 48_000 / 1_000_000_000).unwrap()
        };
        let (metadata_tx, metadata_rx) = mpsc::sync_channel(METADATA_QUEUE_RECORDS);
        let (raw_tx, raw_rx) = raw_pcm_queue();
        for index in 0..packets {
            metadata_tx
                .try_send(pcm(
                    u64::try_from(index).unwrap(),
                    stamp(index),
                    packet_frames,
                ))
                .expect("metadata queue holds a 1.2 s stall");
            raw_tx
                .try_send(&packet)
                .expect("pcm queue holds a 1.2 s stall");
        }
        let stale_packets = (0..packets)
            .filter(|index| (packets - index - 1) * 10 > 250)
            .count();
        assert!(stale_packets > 0 && stale_packets < packets);

        // The capture clock stays at the sample instant, so a slow runner does
        // not age the buffered tail past 250 ms while the thread is scheduled.
        let clock_now = clock.monotonic;
        let frozen = FrozenTime {
            now: clock_now,
            wall_ns: clock.wall_ns,
        };
        let (out_tx, out_rx) = mpsc::sync_channel(packets);
        let stats = Arc::new(AudioCaptureStats::default());
        let stop = Arc::new(AtomicBool::new(false));
        let assemble_stop = Arc::clone(&stop);
        let assemble_stats = Arc::clone(&stats);
        let worker = thread::spawn(move || {
            assemble_pcm_with(
                &frozen,
                CaptureProtocol::Pulse,
                clock,
                metadata_rx,
                raw_rx,
                out_tx,
                &assemble_stop,
                &assemble_stats,
            )
        });
        let total_frames = u64::try_from(packets * packet_frames).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if worker.is_finished() {
                break;
            }
            if stats.captured_frames() + stats.dropped_frames() >= total_frames {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        stop.store(true, Ordering::Release);
        let result = worker.join().expect("assembler thread");
        assert!(result.is_ok(), "{result:?}");

        let fresh: Vec<_> = out_rx.try_iter().collect();
        assert!(stats.dropped_frames() >= u64::try_from(stale_packets * packet_frames).unwrap());
        assert!(!fresh.is_empty());
        assert_eq!(
            fresh.len() * packet_frames,
            usize::try_from(stats.captured_frames()).unwrap()
        );
        assert_eq!(
            stats.dropped_frames() + stats.captured_frames(),
            total_frames
        );
        for frame in &fresh {
            assert_eq!(frame.samples, vec![0.0; packet_frames * 2]);
            assert!(
                clock_now.saturating_duration_since(frame.captured_at)
                    <= BUS_DEADLINE_MAX_CAPTURE_AGE
            );
        }
        drop(metadata_tx);
        drop(raw_tx);
    }

    /// On-device check (release test 147, plan 0001): opens the real Pulse
    /// worker on `VIDEORC_PULSE_TEST_SOURCE` with `VIDEORC_PULSE_TEST_FFMPEG`
    /// and requires ~8 s of continuous, finite PCM without the worker
    /// stopping. A loaded-host false wall-clock stop needs a longer run
    /// (1080p encode + `stress-ng --cpu` on the same cores).
    /// `cargo test … pulse_worker_keeps_delivering -- --ignored`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a PulseAudio/PipeWire source and the bundled FFmpeg"]
    fn pulse_worker_keeps_delivering_from_a_real_source() {
        let source = std::env::var("VIDEORC_PULSE_TEST_SOURCE").expect("VIDEORC_PULSE_TEST_SOURCE");
        let ffmpeg = std::env::var("VIDEORC_PULSE_TEST_FFMPEG").expect("VIDEORC_PULSE_TEST_FFMPEG");
        let id = crate::linux_pulse_audio::linux_pulse_microphone_id(&source);
        let input = open(&ffmpeg, &id).unwrap();
        let started = Instant::now();
        let mut frames = 0_usize;
        let mut last_micros = None;
        while started.elapsed() < Duration::from_secs(8) {
            match input.receiver.recv_timeout(Duration::from_millis(500)) {
                Ok(frame) => {
                    assert!(frame.samples.iter().all(|sample| sample.is_finite()));
                    if let Some(last) = last_micros {
                        assert!(frame.timestamp_micros > last, "timestamps regressed");
                    }
                    last_micros = Some(frame.timestamp_micros);
                    frames += frame.samples.len() / 2;
                }
                Err(error) => panic!(
                    "the worker stopped delivering ({error}): {:?}",
                    input.failure.lock().unwrap()
                ),
            }
        }
        let failure = input.failure.lock().unwrap().clone();
        assert!(failure.is_none(), "{failure:?}");
        assert!(frames >= 48_000 * 7, "only {frames} frames in 8 s");
        eprintln!(
            "pulse worker: {frames} frames in {:?}, last timestamp {:?} us",
            started.elapsed(),
            last_micros
        );
    }

    /// A starved capture thread costs audio, never the microphone. A loaded
    /// UHD 620 laptop (stream and recording at 1080p30) delivered Intel SST
    /// buffers 102-267 ms late; the worker refused each one past 100 ms and
    /// the microphone stopped for 3-15 s at a time. This pauses the real
    /// worker for 250 ms every 700 ms, so every stall delivers a buffer later
    /// than the old cap, and requires the backend to keep the microphone.
    /// `VIDEORC_DSHOW_TEST_FFMPEG` is the output `ffmpeg.exe` with the built
    /// `ffmpeg-capture.exe` beside it; `VIDEORC_DSHOW_TEST_MICROPHONE` is the
    /// device's DirectShow name.
    /// `cargo test … dshow_worker_rides_out -- --ignored --nocapture`.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "needs a DirectShow microphone and the built capture worker"]
    fn dshow_worker_rides_out_capture_thread_stalls_from_a_real_microphone() {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtSuspendProcess(process: HANDLE) -> i32;
            fn NtResumeProcess(process: HANDLE) -> i32;
        }

        let name =
            std::env::var("VIDEORC_DSHOW_TEST_MICROPHONE").expect("VIDEORC_DSHOW_TEST_MICROPHONE");
        let ffmpeg = std::env::var("VIDEORC_DSHOW_TEST_FFMPEG").expect("VIDEORC_DSHOW_TEST_FFMPEG");
        let id = format!(
            "microphone:windows-dshow:{}",
            name.bytes()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let input = open(&ffmpeg, &id).unwrap();

        // The worker is this test's own child: match it by parent PID.
        let worker = unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut found = None;
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let exe = String::from_utf16_lossy(&entry.szExeFile);
                if entry.th32ParentProcessID == std::process::id()
                    && exe.trim_end_matches('\0') == "ffmpeg-capture.exe"
                {
                    found = Some(entry.th32ProcessID);
                }
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
            found.expect("the capture worker child")
        };
        let handle = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, false, worker) }.unwrap();
        let handle_bits = handle.0 as usize;

        let run = Duration::from_secs(30);
        let started = Instant::now();
        let done = Arc::new(AtomicBool::new(false));
        let staller_done = done.clone();
        let staller = thread::spawn(move || {
            let handle = HANDLE(handle_bits as *mut _);
            thread::sleep(Duration::from_secs(2));
            let mut stalls = 0;
            while !staller_done.load(Ordering::Acquire) {
                unsafe { NtSuspendProcess(handle) };
                thread::sleep(Duration::from_millis(250));
                unsafe { NtResumeProcess(handle) };
                stalls += 1;
                thread::sleep(Duration::from_millis(700));
            }
            stalls
        });
        let mut frames = 0_usize;
        let mut last_micros = None;
        let mut failed = None;
        while started.elapsed() < run {
            match input.receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(frame) => {
                    assert!(frame.samples.iter().all(|sample| sample.is_finite()));
                    if let Some(last) = last_micros {
                        assert!(frame.timestamp_micros > last, "timestamps regressed");
                    }
                    last_micros = Some(frame.timestamp_micros);
                    frames += frame.samples.len() / 2;
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        // Resume before judging, so a failed run never leaves the worker paused.
        done.store(true, Ordering::Release);
        let stalls = staller.join().unwrap();
        let _ = unsafe { CloseHandle(handle) };
        let failure = input.failure.lock().unwrap().clone();
        assert!(
            failed.is_none() && failure.is_none(),
            "the worker stopped delivering after {stalls} stalls ({failed:?}): {failure:?}"
        );
        assert!(stalls >= 25, "only {stalls} stalls");
        // A quarter of the run is paused; the age check drops what a stall
        // makes stale. Half the run must still reach the session.
        assert!(frames >= 48_000 * 15, "only {frames} frames in 30 s");
        eprintln!(
            "dshow worker: {stalls} stalls of 250 ms, {frames} frames in {:?}, {} dropped",
            started.elapsed(),
            input.stats.dropped_frames()
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_directshow_worker_runs_above_normal_priority() {
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetPriorityClass};

        // It waits on its open stdin until it is killed below.
        let mut command = Command::new("cmd.exe");
        command
            .creation_flags(capture_creation_flags(CaptureProtocol::DirectShow))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn_owned_std(&mut command).unwrap();
        // SAFETY: the child's own process handle, open while `child` lives.
        let class = unsafe { GetPriorityClass(HANDLE(child.as_raw_handle())) };
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(class, ABOVE_NORMAL_PRIORITY_CLASS.0);
    }

    #[test]
    fn a_pulse_microphone_id_resolves_to_its_source_name_on_linux_only() {
        let id = crate::linux_pulse_audio::linux_pulse_microphone_id("videorc_test_tone");
        // No FFmpeg to list sources with: an unknown listing still resolves.
        let resolved = resolve_target("/nonexistent/videorc-ffmpeg", &id);
        if cfg!(target_os = "linux") {
            let (device, name) = resolved.unwrap();
            assert_eq!(device, "videorc_test_tone");
            assert_eq!(name, "videorc_test_tone");
        } else {
            assert!(resolved.unwrap_err().to_string().contains("require Linux"));
        }
        let hostile = crate::linux_pulse_audio::linux_pulse_microphone_id("-filter_complex");
        if cfg!(target_os = "linux") {
            assert!(resolve_target("/nonexistent/videorc-ffmpeg", &hostile).is_err());
        }
    }

    #[test]
    fn capture_metadata_refuses_stats_substrings_and_keeps_interleaved_log_records() {
        let now = Instant::now();
        let with_stats = format!("size=0 bitrate=N/A rate=48000 {}", metadata());
        assert!(avf_anchor(&with_stats, &pair(now)).is_ok());
        let clock_line = format!("size=0 bitrate=N/A {}", metadata());
        assert!(avf_anchor(&clock_line, &pair(now)).is_ok());
        let audio = pcm(0, 0, 480);
        for combined in [
            format!("{audio} {}", metadata()),
            format!("{} {audio}", metadata()),
        ] {
            let records = metadata_records(&combined);
            assert_eq!(records.len(), 2);
            let clock = records
                .iter()
                .find(|line| line.contains("VIDEORC_AVF_CLOCK"))
                .unwrap();
            let pcm = records
                .iter()
                .find(|line| line.starts_with("ashowinfo"))
                .unwrap();
            assert!(avf_anchor(clock, &pair(now)).is_ok());
            assert_eq!(parse_pcm_description(pcm).unwrap().frames, 480);
        }
        let malformed = metadata().replace("rate=48000", "rate=oops");
        let error = avf_anchor(&malformed, &pair(now)).unwrap_err().to_string();
        assert!(error.contains("rate="));
        assert!(error.contains("oops"));
        assert!(metadata_records("bitrate=N/A progress=continue").is_empty());
    }

    fn dshow_metadata() -> String {
        "VIDEORC_DSHOW_CLOCK version=1 sample_100ns=100000 graph_100ns=200000 wall_before_100ns=9900000 wall_after_100ns=9900100 bytes=1920 frames=480 rate=48000 channels=2 bits=16 format=1".into()
    }

    #[test]
    fn dshow_mapping_uses_capture_bracket_not_log_delivery_and_rejects_clock_errors() {
        let now = Instant::now();
        let mapping = pair(now);
        let anchor = dshow_anchor(&dshow_metadata(), &mapping).unwrap();
        // The packet starts10ms before callback; callback UTC is~10ms before
        // backend paired sample. No stderr-arrival argument enters this mapping.
        assert_eq!(
            now.duration_since(anchor.captured_start),
            Duration::from_micros(19_995)
        );
        for bad in [
            dshow_metadata().replace("wall_after_100ns=9900100", "wall_after_100ns=9899999"),
            dshow_metadata().replace("wall_after_100ns=9900100", "wall_after_100ns=9920000"),
            dshow_metadata().replace("graph_100ns=200000", "graph_100ns=1"),
            dshow_metadata().replace("frames=480", "frames=481"),
            dshow_metadata().replace("format=1", "format=6"),
            dshow_metadata().replace("bits=16", "bits=12"),
            dshow_metadata().replace("sample_100ns=100000", "sample_100ns=-1"),
        ] {
            assert!(dshow_anchor(&bad, &mapping).is_err());
        }
        assert_eq!(
            classify_wall_offset(wall_offset_ns(&mapping, now, 1_000_000_000)),
            WallOffsetKind::Steady
        );
        assert_eq!(
            classify_wall_offset(wall_offset_ns(&mapping, now, 2_000_000_000)),
            WallOffsetKind::Step
        );
        let uncertain = ClockPair {
            uncertainty: Duration::from_millis(3),
            ..mapping
        };
        assert!(dshow_anchor(&dshow_metadata(), &uncertain).is_err());
    }

    #[test]
    fn a_six_millisecond_preemption_gap_is_not_a_wall_clock_change() {
        let now = Instant::now();
        let pair = pair(now);
        // The two monotonic reads are 6 ms apart: skip, never treat as a step.
        assert!(bracket_wall_sample(now, pair.wall_ns, now + Duration::from_millis(6)).is_none());
        let tight =
            bracket_wall_sample(now, pair.wall_ns, now + Duration::from_micros(400)).unwrap();
        assert_eq!(
            classify_wall_offset(wall_offset_ns(&pair, tight.0, tight.1)),
            WallOffsetKind::Steady
        );
    }

    #[test]
    fn a_persistent_thirty_millisecond_step_reanchors_and_slew_never_does() {
        let now = Instant::now();
        let pair = pair(now);
        let mut watch = WallStepWatch::default();
        let drift = classify_wall_offset(30_000_000);
        assert_eq!(drift, WallOffsetKind::Drift);
        assert!(!watch.observe(drift));
        assert!(!watch.observe(drift));
        assert!(
            watch.observe(drift),
            "three consecutive 30 ms drifts confirm a step"
        );

        let mut once = WallStepWatch::default();
        assert!(once.observe(classify_wall_offset(50_000_001)));

        let mut slew = WallStepWatch::default();
        // ±2.5 ms of NTP slew for 10 minutes at 1 Hz never confirms.
        for index in 0..(10 * 60) {
            let sign = if index % 2 == 0 { 1 } else { -1 };
            let kind = classify_wall_offset(sign * 2_500_000);
            assert_eq!(kind, WallOffsetKind::Steady);
            assert!(!slew.observe(kind));
        }
        // A 6 ms preemption-sized offset is a single drift, not a stop.
        assert_eq!(classify_wall_offset(6_000_000), WallOffsetKind::Drift);
        let mut one = WallStepWatch::default();
        assert!(!one.observe(WallOffsetKind::Drift));
        assert_eq!(
            wall_offset_ns(&pair, now, pair.wall_ns + 6_000_000).unsigned_abs(),
            6_000_000
        );
    }

    #[test]
    fn dshow_video_identity_uses_only_unique_video_monikers() {
        let inventory = r#"[dshow] "Studio" (audio)
[dshow] Alternative name "@device_audio"
[dshow] "Studio" (video)
[dshow] Alternative name "@device_video"
[dshow] "Other" (video)
[dshow] Alternative name "@device_other""#;
        assert_eq!(
            resolve_dshow_video_name(inventory, "Studio").unwrap(),
            "@device_video"
        );
        assert_eq!(
            resolve_dshow_name(inventory, "Studio").unwrap(),
            "@device_audio"
        );
        assert!(
            resolve_dshow_video_name(
                &format!("{inventory}\n[dshow] \"Studio\" (video)"),
                "Studio"
            )
            .is_err()
        );
        assert!(
            resolve_dshow_video_name(
                "[dshow] \"Camera:audio=Other\" (video)",
                "Camera:audio=Other"
            )
            .is_err()
        );
    }

    /// A Logitech C920 behind the Windows Camera Frame Server, as FFmpeg lists
    /// it: its PnP moniker, then a `@device_sw_` proxy that failed to open
    /// with an I/O error. The PnP moniker is the one opened.
    #[test]
    fn dshow_device_with_several_monikers_opens_its_pnp_interface() {
        let pnp = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let proxy = r"@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}";
        let inventory = format!(
            r#"[in#0 @ 0000020120b34800] "Pixel 8 (Windows Virtual Camera)" (video)
[in#0 @ 0000020120b34800]   Alternative name "@device_pnp_\\?\swd#vcamdevapi#2033cab0#{{65e8773d-8f56-11d0-a3b9-00a0c9223196}}\{{fcebba03-9d13-4c13-9940-cc84fcd132d1}}"
[in#0 @ 0000020120b34800] "HD Pro Webcam C920" (video)
[in#0 @ 0000020120b34800]   Alternative name "{pnp}"
[in#0 @ 0000020120b34800]   Alternative name "{proxy}"
[in#0 @ 0000020120b34800] "Microphone (HD Pro Webcam C920)" (audio)
[in#0 @ 0000020120b34800]   Alternative name "@device_cm_{{33D9A762-90C8-11D0-BD43-00A0C911CE86}}\wave_{{3591E315-4041-4D55-B0EA-11C8E316F691}}""#
        );
        assert_eq!(
            resolve_dshow_video_name(&inventory, "HD Pro Webcam C920").unwrap(),
            pnp
        );
        assert_eq!(
            resolve_dshow_name(&inventory, "Microphone (HD Pro Webcam C920)").unwrap(),
            r"@device_cm_{33D9A762-90C8-11D0-BD43-00A0C911CE86}\wave_{3591E315-4041-4D55-B0EA-11C8E316F691}"
        );
        // Without a PnP moniker the first one listed is opened, not the last.
        let no_pnp = "[dshow] \"Cam\" (video)\n[dshow] Alternative name \"@device_sw_first\"\n[dshow] Alternative name \"@device_sw_second\"\n";
        assert_eq!(
            resolve_dshow_video_name(no_pnp, "Cam").unwrap(),
            "@device_sw_first"
        );
        // A moniker another device also lists is still refused.
        let shared =
            format!("{inventory}\n[dshow] \"Other\" (video)\n[dshow] Alternative name \"{pnp}\"\n");
        assert!(resolve_dshow_video_name(&shared, "HD Pro Webcam C920").is_err());
    }

    #[test]
    fn dshow_twin_cameras_each_resolve_to_their_own_moniker_and_never_guess() {
        use crate::camera_capture::{
            MediaFoundationCameraEntry, parse_windows_dshow_camera_identity,
            windows_cameras_from_media_foundation, windows_dshow_camera_device_id,
        };

        let mf_link_1 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&2800B706&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let mf_link_2 = r"\\?\USB#VID_046D&PID_0892&MI_00#6&3A11C902&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
        let dshow_pnp_1 = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let dshow_pnp_2 = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&3a11c902&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let proxy_1 = r"@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{A3FCE0F5-1111}";
        let proxy_2 = r"@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{A3FCE0F5-2222}";

        let devices = windows_cameras_from_media_foundation(vec![
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(mf_link_1.to_string()),
            },
            MediaFoundationCameraEntry {
                friendly_name: "USB Camera".to_string(),
                symbolic_link: Some(mf_link_2.to_string()),
            },
        ]);
        let id_1 = parse_windows_dshow_camera_identity(&devices[0].id).unwrap();
        let id_2 = parse_windows_dshow_camera_identity(&devices[1].id).unwrap();

        let two_cam_inventory = format!(
            r#"[dshow] "USB Camera" (video)
[dshow]   Alternative name "{dshow_pnp_1}"
[dshow]   Alternative name "{proxy_1}"
[dshow] "USB Camera" (video)
[dshow]   Alternative name "{dshow_pnp_2}"
[dshow]   Alternative name "{proxy_2}""#
        );
        assert_eq!(
            resolve_dshow_video_identity(&two_cam_inventory, &id_1).unwrap(),
            dshow_pnp_1
        );
        assert_eq!(
            resolve_dshow_video_identity(&two_cam_inventory, &id_2).unwrap(),
            dshow_pnp_2
        );

        // Old hex-of-name id resolves while unambiguous (only one "USB Camera")...
        let one_cam_inventory = format!(
            r#"[dshow] "USB Camera" (video)
[dshow]   Alternative name "{dshow_pnp_1}"
[dshow]   Alternative name "{proxy_1}""#
        );
        let legacy =
            parse_windows_dshow_camera_identity(&windows_dshow_camera_device_id("USB Camera"))
                .unwrap();
        assert_eq!(
            resolve_dshow_video_identity(&one_cam_inventory, &legacy).unwrap(),
            dshow_pnp_1
        );

        // ...and refuses with the named reason when two twins are present.
        let ambiguous_error = resolve_dshow_video_identity(&two_cam_inventory, &legacy)
            .unwrap_err()
            .to_string();
        assert!(
            ambiguous_error
                .to_ascii_lowercase()
                .contains("plug it back into the port it used"),
            "{ambiguous_error}"
        );

        // A twin id never falls back to another twin or another USB port.
        let moved_error = resolve_dshow_video_identity(&one_cam_inventory, &id_2)
            .unwrap_err()
            .to_string();
        assert!(
            moved_error
                .to_ascii_lowercase()
                .contains("plug it back into the port it used"),
            "{moved_error}"
        );

        // A twin id never matches a `@device_sw_` proxy with no PnP instance path.
        let proxy_only = format!(
            r#"[dshow] "USB Camera" (video)
[dshow]   Alternative name "{proxy_1}""#
        );
        assert!(resolve_dshow_video_identity(&proxy_only, &id_1).is_err());
    }

    #[test]
    fn dshow_identity_is_resolved_in_actual_audio_inventory_and_never_by_arbitrary_name() {
        let inventory = "[dshow] \"Camera\" (video)\n[dshow] Alternative name \"@video\"\n[dshow] \"Microphone\" (audio)\n[dshow] Alternative name \"@audio-1\"\n";
        assert_eq!(
            resolve_dshow_name(inventory, "Microphone").unwrap(),
            "@audio-1"
        );
        assert!(resolve_dshow_name(inventory, "Camera").is_err());
        assert!(resolve_dshow_name(inventory, "Missing").is_err());
        // Plan 065: a device absent from the inventory is the one failure a
        // backup capture cannot recover from, so it is typed.
        assert_eq!(
            worker_start_failure_kind(&resolve_dshow_name(inventory, "Missing").unwrap_err()),
            Some(WorkerStartFailureKind::DeviceNotInInventory)
        );
        let duplicate = format!(
            "{inventory}[dshow] \"Microphone\" (audio)\n[dshow] Alternative name \"@audio-2\"\n"
        );
        assert!(resolve_dshow_name(&duplicate, "Microphone").is_err());
        let aliased = format!(
            "{inventory}[dshow] \"Other\" (audio)\n[dshow] Alternative name \"@audio-1\"\n"
        );
        assert!(resolve_dshow_name(&aliased, "Microphone").is_err());
        for target in [
            "@audio:video=Camera",
            "Microphone=Other",
            "Microphone:Other",
        ] {
            let injected =
                format!("[dshow] \"Microphone\" (audio)\n[dshow] Alternative name \"{target}\"\n");
            let error = resolve_dshow_name(&injected, "Microphone").unwrap_err();
            // The friendly name is present; only its moniker is unusable, so
            // the direct `audio=<name>` input can still open it.
            assert_eq!(worker_start_failure_kind(&error), None);
        }
        assert!(
            resolve_target("must-not-spawn", "microphone:avfoundation:1")
                .unwrap_err()
                .to_string()
                .contains("unbound device index")
        );
    }

    #[test]
    fn the_dshow_inventory_is_enumerated_once_and_refreshed_only_when_it_must_be() {
        use std::cell::Cell;
        let cache: DshowInventoryCache = Mutex::new(None);
        let worker = std::path::Path::new("ffmpeg-capture.exe");
        let first = "[dshow] \"Mic\" (audio)\n[dshow] Alternative name \"@mic\"\n";
        let refreshes = Cell::new(0);
        let fetch = |text: &'static str| {
            let refreshes = &refreshes;
            move || {
                refreshes.set(refreshes.get() + 1);
                Ok(text.to_string())
            }
        };
        let now = Instant::now();
        let resolve =
            |name: &'static str| move |inventory: &str| resolve_dshow_name(inventory, name);

        assert_eq!(
            resolve_with_inventory_cache(&cache, worker, now, resolve("Mic"), fetch(first))
                .unwrap(),
            "@mic"
        );
        assert_eq!(refreshes.get(), 1);
        // A second session start costs no child process.
        assert_eq!(
            resolve_with_inventory_cache(&cache, worker, now, resolve("Mic"), fetch(first))
                .unwrap(),
            "@mic"
        );
        assert_eq!(refreshes.get(), 1);

        // A microphone connected after the last enumeration triggers exactly
        // one refresh, and the refreshed inventory is kept.
        let with_usb = "[dshow] \"Mic\" (audio)\n[dshow] Alternative name \"@mic\"\n[dshow] \"USB\" (audio)\n[dshow] Alternative name \"@usb\"\n";
        assert_eq!(
            resolve_with_inventory_cache(&cache, worker, now, resolve("USB"), fetch(with_usb))
                .unwrap(),
            "@usb"
        );
        assert_eq!(refreshes.get(), 2);
        assert_eq!(
            resolve_with_inventory_cache(&cache, worker, now, resolve("USB"), fetch(with_usb))
                .unwrap(),
            "@usb"
        );
        assert_eq!(refreshes.get(), 2);

        // Still missing after the refresh: typed, so the session records silence.
        let missing =
            resolve_with_inventory_cache(&cache, worker, now, resolve("Gone"), fetch(with_usb))
                .unwrap_err();
        assert_eq!(
            worker_start_failure_kind(&missing),
            Some(WorkerStartFailureKind::DeviceNotInInventory)
        );
        assert_eq!(refreshes.get(), 3);

        // A stale entry or another worker binary is never trusted.
        let later = now + DSHOW_INVENTORY_TTL + Duration::from_secs(1);
        resolve_with_inventory_cache(&cache, worker, later, resolve("Mic"), fetch(first)).unwrap();
        assert_eq!(refreshes.get(), 4);
        resolve_with_inventory_cache(
            &cache,
            std::path::Path::new("other-capture.exe"),
            Instant::now(),
            resolve("Mic"),
            fetch(first),
        )
        .unwrap();
        assert_eq!(refreshes.get(), 5);

        // A failed refresh surfaces its typed error and keeps the old entry.
        let timed_out =
            resolve_with_inventory_cache(&cache, worker, Instant::now(), resolve("Nope"), || {
                Err(probe_error(
                    "device inventory",
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "slow"),
                ))
            })
            .unwrap_err();
        assert_eq!(
            worker_start_failure_kind(&timed_out),
            Some(WorkerStartFailureKind::ProbeTimedOut)
        );
        assert!(cache.lock().unwrap().is_some());
    }

    #[test]
    fn discovery_warms_the_inventory_only_when_the_microphone_set_changed() {
        let cache: DshowInventoryCache = Mutex::new(None);
        let worker = std::path::Path::new("ffmpeg-capture.exe");
        let now = Instant::now();
        let names = |list: &[&str]| {
            list.iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>()
        };
        let inventory = || Ok("[dshow] \"A\" (audio)\n".to_string());
        assert!(warm_inventory_cache(&cache, worker, names(&["B", "A"]), now, inventory).unwrap());
        // Same set in another order: nothing to do.
        assert!(!warm_inventory_cache(&cache, worker, names(&["A", "B"]), now, inventory).unwrap());
        // A device came or went: enumerate again.
        assert!(warm_inventory_cache(&cache, worker, names(&["A"]), now, inventory).unwrap());
        // A session-start refresh leaves the set unknown, so the next
        // discovery re-warms once rather than trusting it.
        resolve_with_inventory_cache(
            &cache,
            worker,
            now + DSHOW_INVENTORY_TTL,
            |text| resolve_dshow_name(text, "A"),
            inventory,
        )
        .unwrap();
        assert!(warm_inventory_cache(&cache, worker, names(&["A"]), now, inventory).unwrap());
    }

    #[test]
    fn probe_failures_are_typed_so_a_session_can_fall_back() {
        let timed_out = probe_error(
            "device inventory",
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Owned child exceeded its 2000ms deadline.",
            ),
        );
        assert_eq!(
            worker_start_failure_kind(&timed_out),
            Some(WorkerStartFailureKind::ProbeTimedOut)
        );
        assert!(
            timed_out
                .to_string()
                .contains("device inventory probe timed out")
        );
        let spawn_failed = probe_error(
            "protocol",
            std::io::Error::new(std::io::ErrorKind::NotFound, "missing"),
        );
        assert_eq!(worker_start_failure_kind(&spawn_failed), None);
        // The typed kind survives the context layers session_audio adds.
        let wrapped = timed_out.context("Microphone opening failed");
        assert_eq!(
            worker_start_failure_kind(&wrapped),
            Some(WorkerStartFailureKind::ProbeTimedOut)
        );
    }

    #[test]
    #[ignore = "owned child fixture launched explicitly by the lifecycle test"]
    fn capture_worker_child() {
        use std::io::Write;
        let address =
            std::env::var("VIDEORC_CAPTURE_WORKER_TEST_ADDRESS").expect("fixture address");
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream.write_all(&[1]).unwrap();
        let mut stop = [0];
        let _ = stream.read_exact(&mut stop);
    }

    #[tokio::test]
    async fn capture_worker_drop_kills_and_reaps_only_its_ready_owned_child() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "audio_capture_adapter::tests::capture_worker_child",
                "--ignored",
            ])
            .env(
                "VIDEORC_CAPTURE_WORKER_TEST_ADDRESS",
                listener.local_addr().unwrap().to_string(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = spawn_owned_std(&mut command).unwrap();
        let pid = child.id();
        let owner = Worker {
            child,
            stop: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
        };
        let ready = tokio::time::timeout(Duration::from_secs(5), async {
            let (mut socket, _) = listener.accept().await?;
            if socket.read_u8().await? != 1 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Invalid child readiness acknowledgement",
                ));
            }
            Ok::<_, std::io::Error>(socket)
        })
        .await;
        let (closed_tx, mut closed_rx) = tokio::sync::oneshot::channel();
        thread::spawn(move || {
            drop(owner);
            let _ = closed_tx.send(());
        });
        let closed = tokio::time::timeout(Duration::from_secs(5), &mut closed_rx).await;
        if closed.is_err() {
            let _ = crate::process_job::terminate_process(pid, true);
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut closed_rx).await;
        }
        assert!(
            closed.is_ok(),
            "capture worker cleanup did not finish within its deadline"
        );
        assert!(
            ready.is_ok_and(|ready| ready.is_ok()),
            "owned child did not acknowledge readiness"
        );
        assert!(!crate::process_job::process_is_running(pid).unwrap());
    }
}

//! The backup microphone: a plain FFmpeg capture for a microphone the capture
//! worker could not open. It feeds the session audio bus like the worker does,
//! so mute, gain, noise reduction and the other sources work as always.
//!
//! Its PCM comes without capture times. [`ArrivalClock`] places it by counting
//! samples against the moments it arrived, and says for every piece in which
//! span it can have been captured, for the mute.
use super::*;

/// How long sound may have been on its way before it could be read, unseen by
/// the count: in the device, the system and the pipe.
const TRANSIT_AT_MOST: Duration = Duration::from_millis(250);
/// The sound of the first second is not used: the device hands over what it
/// held while FFmpeg started, and the count needs a few on-time arrivals.
pub(crate) const SETTLING: Duration = Duration::from_secs(1);
/// The part of [`SETTLING`] that says nothing about how late arrivals are.
const FIRST_RUSH: Duration = Duration::from_millis(300);
/// How much sound still counts by the older time too after the place moved. In
/// sound, not in time: while FFmpeg stands still, nothing on the way comes in.
/// More than everything on the way can hold: 12.3 s, at 8 kHz mono in FFmpeg's
/// real-time buffer (`the_backup_holds_no_more_sound_than_the_span_is_held`).
const SPAN_HELD: Duration = Duration::from_secs(15);
/// Sound this much behind the count is late; a clock this much ahead of the
/// arrivals settled on late ones.
const OFF_TIME: Duration = Duration::from_millis(40);
/// Half of the time in which late sound must neither come sooner nor later
/// before it counts as a gap in the device. Sound that was held up comes in
/// faster than it was made, and is late by less and less.
const GAP_HALF: Duration = Duration::from_millis(200);
const GAP_SPREAD: Duration = Duration::from_millis(30);
/// How much later than while the clock settled sound may come and still be waited
/// for. The mix keeps next to no room beyond the age it is told, so without this
/// a device that falls behind by less than [`OFF_TIME`] loses the start of every
/// buffer. Longer is a hiccup: the voice must not stay that far behind.
const LATER_AT_MOST: Duration = Duration::from_millis(80);
/// How much sound in time, at least, takes the wait back.
const LATER_HELD: Duration = Duration::from_secs(30);
/// The most a hand-over age may say, as for Pulse ([`STEADY_AGE_MAX`]).
const AGE_AT_MOST: Duration = STEADY_AGE_MAX;
/// FFmpeg's DirectShow buffer, in bytes of the device's own format.
const RTBUFSIZE: &str = "262144";
/// What the direct input always asked DirectShow for.
const DSHOW_BUFFER_MS: &str = "100";

fn length(frames: u64) -> Duration {
    Duration::from_nanos((u128::from(frames) * 1_000_000_000 / 48_000) as u64)
}

/// `by` before `at`, or `at` itself where the system's clock does not go back
/// that far (it began with the computer).
fn before(at: Instant, by: Duration) -> Instant {
    at.checked_sub(by).unwrap_or(at)
}

fn frames_in(time: Duration) -> u64 {
    (time.as_nanos() * 48_000 / 1_000_000_000) as u64
}

/// Where a piece of sound goes, and when it can have been captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placed {
    /// Its first sample by the count, without the gaps nobody recorded.
    timestamp_micros: u64,
    /// Its end.
    captured_at: Instant,
    within: (Instant, Instant),
}

/// Sound that stays late, in two halves of the time it is watched.
#[derive(Debug, Clone, Copy)]
struct Late {
    since: Instant,
    least: [Duration; 2],
}

/// Capture times from arrivals. A sample cannot be newer than its arrival, and
/// the count says how old it is when the arrivals are held up. Whether late
/// sound was held up or the device made a pause is a guess; it decides only the
/// place on the timeline, never what a mute covers.
#[derive(Debug)]
struct ArrivalClock {
    opened_at: Instant,
    /// Samples read since the start, the unused first ones too.
    count: u64,
    /// The count and the arrival of each piece while the clock settles.
    settling: Vec<(u64, Instant)>,
    /// When sample 0 was captured, by the earliest arrivals.
    origin: Option<Instant>,
    /// The origin as the mix has it from the count: it follows by 0.1 % only.
    mix_origin: Instant,
    /// Samples by which gaps moved the place forward.
    moved: u64,
    /// Older origins that still count for the span, each up to its own sample: a
    /// device that pauses again and again must not add up all its pauses.
    held: Vec<(Instant, u64)>,
    late: Option<Late>,
    /// How old a piece's first sample is when it arrives: as it settled, and
    /// what the mix is to wait for now.
    settled_age: Duration,
    age: Duration,
    /// The oldest piece of the last stretch and of this one, which ends at a
    /// sample.
    oldest: [Duration; 2],
    stretch_end: u64,
}

impl ArrivalClock {
    fn new(opened_at: Instant) -> Self {
        Self {
            opened_at,
            count: 0,
            settling: Vec::new(),
            origin: None,
            mix_origin: opened_at,
            moved: 0,
            held: Vec::new(),
            late: None,
            settled_age: Duration::ZERO,
            age: Duration::ZERO,
            oldest: [Duration::ZERO; 2],
            stretch_end: 0,
        }
    }

    /// `None`: the clock settles, or the piece is dropped to bring the count
    /// back to the arrivals.
    fn place(&mut self, frames: usize, arrival: Instant) -> Option<Placed> {
        let start = self.count;
        self.count += frames as u64;
        let Some(mut origin) = self.origin else {
            self.settle(arrival);
            return None;
        };
        let end = origin + length(self.count);
        let lag = arrival.saturating_duration_since(end);
        // Sooner than ever: the origin was late. Later: a device clock may be
        // slow, by as much as the mix follows.
        let step = length(frames as u64) / 1_000;
        origin = before(origin, end.saturating_duration_since(arrival));
        origin += lag.min(step);
        if self.mix_origin.saturating_duration_since(origin) > OFF_TIME {
            // The arrivals so far were late and the count runs ahead of them.
            // Without this piece, what follows was captured later by its length.
            self.count = start;
            self.origin = Some(origin + length(frames as u64));
            self.late = None;
            return None;
        }
        self.mix_origin = origin.clamp(before(self.mix_origin, step), self.mix_origin + step);
        self.origin = Some(origin);
        self.held.retain(|(_, until)| start < *until);
        if let Some(gap) = self.gap(lag, arrival) {
            self.hold(origin);
            self.moved += frames_in(gap);
            origin += gap;
            self.origin = Some(origin);
            self.mix_origin += gap;
        }
        self.follow_age(arrival.saturating_duration_since(self.mix_origin + length(start)));
        let held = self.held.iter().map(|(held, _)| *held);
        let oldest = held.fold(origin, Instant::min);
        Some(Placed {
            timestamp_micros: (start + self.moved) * 1_000_000 / 48_000,
            captured_at: (origin + length(self.count)).min(arrival),
            within: (
                before((oldest + length(start)).min(arrival), TRANSIT_AT_MOST),
                arrival,
            ),
        })
    }

    /// A piece of this `age` came: more than the settled age counts at once, and
    /// until a whole stretch was younger.
    fn follow_age(&mut self, age: Duration) {
        if self.count >= self.stretch_end {
            self.oldest = [self.oldest[1], Duration::ZERO];
            self.stretch_end = self.count + frames_in(LATER_HELD);
        }
        self.oldest[1] = self.oldest[1].max(age);
        let most = (self.settled_age + LATER_AT_MOST).min(AGE_AT_MOST);
        self.age = self.oldest[0].max(self.oldest[1]);
        self.age = self.age.clamp(self.settled_age, most);
    }

    /// Counts `origin` for the span too, until all that was on the way now is in.
    fn hold(&mut self, origin: Instant) {
        self.held.push((origin, self.count + frames_in(SPAN_HELD)));
    }

    fn settle(&mut self, arrival: Instant) {
        self.settling.push((self.count, arrival));
        let first = self.settling[0].1;
        if arrival.saturating_duration_since(first) < SETTLING {
            return;
        }
        let of = |&(count, arrival): &(u64, Instant)| before(arrival, length(count));
        let origin = self.settling.iter().map(of).min().expect("just pushed");
        self.settled_age = self
            .settling
            .windows(2)
            .filter(|pair| pair[1].1.saturating_duration_since(first) > FIRST_RUSH)
            .map(|pair| {
                pair[1]
                    .1
                    .saturating_duration_since(origin + length(pair[0].0))
            })
            .max()
            .unwrap_or_default()
            .min(AGE_AT_MOST);
        self.age = self.settled_age;
        self.origin = Some(origin);
        self.mix_origin = origin;
        // Nothing was captured before the start, and this alone is certain
        // about sound the device held then.
        self.hold(self.opened_at.min(origin));
        self.settling = Vec::new();
    }

    /// The length of a gap in the device, once late sound has kept coming at
    /// normal speed and equally late.
    fn gap(&mut self, lag: Duration, arrival: Instant) -> Option<Duration> {
        if lag < OFF_TIME {
            self.late = None;
            return None;
        }
        let new = Late {
            since: arrival,
            least: [lag, Duration::MAX],
        };
        let late = self.late.get_or_insert(new);
        let watched = arrival.saturating_duration_since(late.since);
        let half = usize::from(watched >= GAP_HALF);
        late.least[half] = late.least[half].min(lag);
        if watched < GAP_HALF * 2 {
            return None;
        }
        let [first, second] = late.least;
        let gap = first.min(second);
        if second + GAP_SPREAD < first {
            self.late = Some(new);
            return None;
        }
        self.late = None;
        Some(gap)
    }

    /// The age past which a piece is too old for the mix.
    fn stale_after(&self) -> Duration {
        BUS_DEADLINE_MAX_CAPTURE_AGE.max(self.age + STEADY_AGE_ALLOWANCE)
    }
}

/// The device behind `id`, by the name the system knows. No list is read: a
/// list that takes too long is one reason to be here.
fn plain_device(id: &str) -> Result<(String, CaptureProtocol)> {
    let (device, protocol) = if let Some(name) = crate::audio::parse_windows_dshow_microphone_id(id)
    {
        (name, CaptureProtocol::DirectShow)
    } else if let Some(source) = crate::linux_pulse_audio::parse_linux_pulse_microphone_id(id) {
        (source, CaptureProtocol::Pulse)
    } else {
        bail!("There is no backup capture for this microphone");
    };
    if device.is_empty() || device.starts_with('-') || device.contains(['\0', '\r', '\n']) {
        bail!("Invalid microphone identity");
    }
    Ok((device, protocol))
}

fn plain_command(ffmpeg: &str, device: &str, protocol: CaptureProtocol) -> Command {
    let mut command = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(capture_creation_flags(protocol));
    }
    command.args([
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "warning",
    ]);
    command.args(crate::ffmpeg_input_queue::input_thread_queue_size("4"));
    command.args(["-probesize", "32", "-analyzeduration", "0"]);
    if protocol == CaptureProtocol::Pulse {
        command.envs(crate::linux_pulse_audio::pulse_pinned_source_env());
        command.args([
            "-f",
            "pulse",
            "-sample_rate",
            "48000",
            "-channels",
            "2",
            "-fragment_size",
            "1920",
            "-i",
            device,
        ]);
    } else {
        command.args([
            "-f",
            "dshow",
            "-audio_buffer_size",
            DSHOW_BUFFER_MS,
            "-rtbufsize",
            RTBUFSIZE,
            "-i",
            &format!("audio={device}"),
        ]);
    }
    command.args([
        "-map",
        "0:a:0",
        "-vn",
        "-af",
        "aresample=48000:async=0,aformat=sample_fmts=flt:channel_layouts=stereo",
        "-c:a",
        "pcm_f32le",
        "-f",
        "f32le",
        // Without it FFmpeg keeps up to 85 ms back.
        "-flush_packets",
        "1",
        "pipe:1",
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[cfg(test)]
pub(super) fn command_snapshots() -> Vec<(String, Vec<String>)> {
    [
        ("directshow backup", CaptureProtocol::DirectShow),
        ("pulse backup", CaptureProtocol::Pulse),
    ]
    .into_iter()
    .map(|(name, protocol)| {
        let command = plain_command("ffmpeg", "lab-device", protocol);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        (name.to_string(), args)
    })
    .collect()
}

/// Reads PCM until it ends or `stop`, and hands it on with its times. `now` is
/// read directly after each read, so nothing that waits here hides in it.
fn relay_pcm(
    mut pcm: impl Read,
    mut clock: ArrivalClock,
    mut now: impl FnMut() -> Instant,
    output: &mpsc::SyncSender<AudioFrame>,
    stop: &AtomicBool,
    stats: &AudioCaptureStats,
) -> Result<()> {
    let mut bytes = [0_u8; 8192];
    let mut rest = Vec::new();
    while !stop.load(Ordering::Acquire) {
        let count = pcm
            .read(&mut bytes)
            .context("The backup microphone could not be read")?;
        let arrival = now();
        if count == 0 {
            bail!("The backup microphone stopped");
        }
        rest.extend_from_slice(&bytes[..count]);
        let whole = rest.len() / 8 * 8;
        let samples: Vec<f32> = rest[..whole]
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes(sample.try_into().expect("four-byte PCM sample")))
            .collect();
        rest.drain(..whole);
        if samples.is_empty() {
            continue;
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            bail!("The backup microphone sent a non-finite sample");
        }
        let settled = clock.origin.is_some();
        let frames = samples.len() / 2;
        let placed = clock.place(frames, arrival);
        if clock.origin.is_some() {
            stats.settle_hand_over_age(clock.age);
        }
        if !settled && clock.origin.is_some() {
            tracing::info!(
                age_ms = clock.age.as_millis() as u64,
                "Backup microphone settled"
            );
        }
        let Some(placed) = placed.filter(|placed| {
            arrival.saturating_duration_since(placed.captured_at) <= clock.stale_after()
        }) else {
            if settled {
                stats.record_dropped_frames(frames as u64);
            }
            continue;
        };
        stats.record_captured_frames(frames as u64);
        record_levels(stats, &samples);
        match output.try_send(AudioFrame {
            timestamp_micros: placed.timestamp_micros,
            captured_at: placed.captured_at,
            captured_within: Some(placed.within),
            sample_rate: 48_000,
            channels: 2,
            samples,
        }) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => stats.record_dropped_frames(frames as u64),
            Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
        }
    }
    Ok(())
}

/// Opens the backup capture. Its first sound comes after [`SETTLING`].
pub(crate) fn open_plain(ffmpeg: &str, device_id: &str) -> Result<CapturedInput> {
    let (device, protocol) = plain_device(device_id)?;
    // Before the process: nothing it sends was captured earlier.
    let clock = ArrivalClock::new(Instant::now());
    capture_plain(plain_command(ffmpeg, &device, protocol), device, clock)
}

fn capture_plain(
    mut command: Command,
    device: String,
    clock: ArrivalClock,
) -> Result<CapturedInput> {
    let child = spawn_owned_std(&mut command)?;
    let stop = Arc::new(AtomicBool::new(false));
    let failure: Failure = Arc::new(Mutex::new(None));
    let stop_cause: Failure = Arc::new(Mutex::new(None));
    let stderr_tail: StderrTail = Arc::new(Mutex::new(WorkerStderrTail::new(vec![device.clone()])));
    let stats = Arc::new(AudioCaptureStats::default());
    stats.mark_backup();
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
        .context("Capture message pipe is unavailable")?;
    // About 340 ms of 21 ms reads; the mix takes them every 10 ms.
    let (pcm_tx, receiver) = mpsc::sync_channel::<AudioFrame>(16);
    let read = (
        stop.clone(),
        failure.clone(),
        stop_cause.clone(),
        stats.clone(),
        stderr_tail.clone(),
    );
    owner.threads.push(
        thread::Builder::new()
            .name("backup-mic-read".into())
            .spawn(move || {
                #[cfg(windows)]
                let _mmcss = crate::windows_mmcss::MmcssTask::join();
                let (stop, failure, stop_cause, stats, tail) = read;
                let result = relay_pcm(stdout, clock, Instant::now, &pcm_tx, &stop, &stats);
                // The reason before the queue closes: the session reads a
                // closed queue as the stop.
                if let Err(error) = result
                    && !stop.load(Ordering::Acquire)
                {
                    record_assembler_failure(&error, &tail, &failure, &stop_cause);
                }
                drop(pcm_tx);
            })?,
    );
    let log = (failure.clone(), stop_cause.clone(), stderr_tail.clone());
    owner.threads.push(
        thread::Builder::new()
            .name("backup-mic-log".into())
            .spawn(move || {
                use std::io::BufRead;
                let (failure, stop_cause, tail) = log;
                for line in BufReader::new(stderr).split(b'\n') {
                    let Ok(line) = line else { break };
                    let text = String::from_utf8_lossy(&line);
                    let text = bounded_prefix(text.trim_end(), MAX_METADATA_BYTES);
                    tail.lock().unwrap_or_else(|p| p.into_inner()).push(&text);
                    record_stderr_failure(&text, &tail, &failure, &stop_cause);
                }
            })?,
    );
    Ok(CapturedInput {
        device_name: device,
        receiver,
        stats,
        owner: Box::new(owner),
        failure,
        stop_cause,
        stderr_tail,
    })
}

#[cfg(test)]
mod tests;

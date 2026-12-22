//! Issue #3214: why FFmpeg stopped reading the session audio FIFO.
//!
//! FFmpeg 8.1's scheduler keeps every output stream within 100 ms of the
//! slowest one (plans 076 and 217), so the audio FIFO stops draining as soon
//! as anything else in the process stops moving. On Windows the audio pipe
//! holds about 21 ms of PCM and the video pipe about 16 s of H.264, so every
//! cause looks the same from the audio bus and none of them shows on the
//! video writer. A scratch harness (the bundled FFmpeg 8.1.2, the session's
//! pipe layout, 2 s faults) gave each cause its own trace:
//!
//! - the video input late: FFmpeg's progress reports keep arriving, its
//!   output time stands still, and no encoded video is written;
//! - FFmpeg not running (starved or suspended): its reports stop, and its own
//!   `elapsed=` clock jumps by the same amount;
//! - FFmpeg's output blocked: reports keep arriving and video keeps being
//!   written, but the output time stands still.
//!
//! A bus whose writes spent little of the stall waiting on FFmpeg was itself
//! late: the machine kept Videorc's audio thread from running.
//!
//! This module keeps a short history of those signals per session and names
//! the one that covered a stall, so a support bundle says why.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How far back the evidence reaches. A stall is explained a moment after it
/// ends, and the bus forgives an output for at most 15 s.
const HISTORY: Duration = Duration::from_secs(60);
/// A bound on each history, whatever the rates.
const MAX_ENTRIES: usize = 4_096;
/// A signal explains a stall when its gap covers at least half of it and is
/// never shorter than this: FFmpeg reports every 500 ms, so a report gap
/// below that is ordinary.
const MIN_COVER: Duration = Duration::from_millis(750);
/// How long an explanation waits for FFmpeg to report past a stall. The
/// bus sees the end of a stall as FFmpeg drains the FIFO, a moment before
/// FFmpeg prints its next report; explained at once, the gap that covered
/// the stall is still open and FFmpeg's own clock across it unknown.
const REPORT_WAIT: Duration = Duration::from_secs(2);
/// Reports past the end of a stall that close the gap that covered it, and
/// the one after it (the stats line can precede a stop, its report follow).
const REPORTS_PAST_STALL: usize = 2;

static SESSIONS: LazyLock<Mutex<HashMap<String, Arc<StallEvidence>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The session's evidence, shared by FFmpeg's stderr relay, the encoder
/// bridge writers and the session monitor. An entry nobody else holds is
/// dropped on the next call, so a finished session does not linger.
pub(crate) fn for_session(session_id: &str) -> Arc<StallEvidence> {
    let mut sessions = SESSIONS.lock().unwrap_or_else(|p| p.into_inner());
    let evidence = sessions.entry(session_id.to_string()).or_default().clone();
    sessions.retain(|_, held| Arc::strong_count(held) > 1);
    evidence
}

#[derive(Debug, Default)]
pub(crate) struct StallEvidence {
    log: Mutex<EvidenceLog>,
}

#[derive(Debug, Default)]
struct EvidenceLog {
    /// `out_time_us` of the report being read.
    pending_media: Option<Duration>,
    /// `elapsed=` of the stats line that precedes the report.
    pending_elapsed: Option<Duration>,
    reports: VecDeque<Report>,
    /// The newest report was FFmpeg's last (`progress=end`).
    finished: bool,
    video: BTreeMap<&'static str, VideoTrack>,
}

#[derive(Debug, Clone, Copy)]
struct Report {
    at: Instant,
    media: Option<Duration>,
    elapsed: Option<Duration>,
}

#[derive(Debug, Default)]
struct VideoTrack {
    /// When a frame was handed to the encoder, and how many it then held.
    submits: VecDeque<(Instant, u32)>,
    /// When encoded video was written to FFmpeg's video FIFO, and how far
    /// the newest frame of that write was behind its schedule.
    writes: VecDeque<(Instant, Option<Duration>)>,
}

impl StallEvidence {
    fn lock(&self) -> std::sync::MutexGuard<'_, EvidenceLog> {
        self.log.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One line of FFmpeg's stderr (`-stats` with `-progress pipe:2`).
    pub(crate) fn observe_ffmpeg_line(&self, line: &str) {
        self.observe_ffmpeg_line_at(line, Instant::now());
    }

    fn observe_ffmpeg_line_at(&self, line: &str, at: Instant) {
        // Most lines carry none of these; they never take the lock the video
        // writers share.
        if !["elapsed=", "out_time_us=", "progress="]
            .iter()
            .any(|key| line.contains(key))
        {
            return;
        }
        let mut log = self.lock();
        // A stats line can share a read with the report that follows it.
        for segment in line.split('\r') {
            let segment = segment.trim();
            if let Some(elapsed) = stats_elapsed(segment) {
                log.pending_elapsed = Some(elapsed);
            }
            if let Some(value) = segment.strip_prefix("out_time_us=") {
                log.pending_media = value.trim().parse::<u64>().ok().map(Duration::from_micros);
            } else if let Some(state) = segment.strip_prefix("progress=") {
                log.finished = state.trim() == "end";
                let report = Report {
                    at,
                    media: log.pending_media.take(),
                    elapsed: log.pending_elapsed.take(),
                };
                push_bounded(&mut log.reports, report, at, |report| report.at);
            }
        }
    }

    /// Each report's output time and FFmpeg clock, oldest first.
    #[cfg(test)]
    pub(crate) fn reports_for_test(&self) -> Vec<(Option<Duration>, Option<Duration>)> {
        self.lock()
            .reports
            .iter()
            .map(|report| (report.media, report.elapsed))
            .collect()
    }

    /// A frame went into the encoder of `track`, which then held
    /// `pending_frames`.
    /// Only the Windows D3D11 path records video, so the video methods are
    /// unused elsewhere.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn video_submitted(&self, track: &'static str, pending_frames: u32) {
        self.video_submitted_at(track, pending_frames, Instant::now());
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn video_submitted_at(&self, track: &'static str, pending_frames: u32, at: Instant) {
        let mut log = self.lock();
        let track = log.video.entry(track).or_default();
        push_bounded(&mut track.submits, (at, pending_frames), at, |entry| {
            entry.0
        });
    }

    /// Encoded video of `track` was written to FFmpeg; its newest frame was
    /// `behind_schedule` late.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn video_written(&self, track: &'static str, behind_schedule: Option<Duration>) {
        self.video_written_at(track, behind_schedule, Instant::now());
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn video_written_at(
        &self,
        track: &'static str,
        behind_schedule: Option<Duration>,
        at: Instant,
    ) {
        let mut log = self.lock();
        let track = log.video.entry(track).or_default();
        push_bounded(&mut track.writes, (at, behind_schedule), at, |entry| {
            entry.0
        });
    }

    /// Whether FFmpeg has reported often enough since `ended_at` to close
    /// the gap that covered the stall, or has finished and reports no more.
    fn reported_past(&self, ended_at: Instant) -> bool {
        let log = self.lock();
        if log.finished {
            return true;
        }
        log.reports
            .iter()
            .rev()
            .take_while(|report| report.at >= ended_at)
            .count()
            >= REPORTS_PAST_STALL
    }

    /// [`Self::explain`] once FFmpeg has reported past the stall, or after
    /// [`REPORT_WAIT`] when it has not (then it still has not run).
    pub(crate) async fn explain_when_reported(
        &self,
        ended_at: Instant,
        duration: Duration,
        bus: BusSide,
    ) -> StallExplanation {
        let deadline = tokio::time::Instant::now() + REPORT_WAIT;
        while !self.reported_past(ended_at) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.explain(ended_at, duration, bus, Instant::now())
    }

    /// Names what covered a stall that ended at `ended_at` after `duration`,
    /// given what the bus saw of it (`bus`).
    pub(crate) fn explain(
        &self,
        ended_at: Instant,
        duration: Duration,
        bus: BusSide,
        now: Instant,
    ) -> StallExplanation {
        let BusSide {
            write_wait,
            unwatched,
        } = bus;
        let log = self.lock();
        let start = ended_at.checked_sub(duration).unwrap_or(ended_at);
        let half = duration / 2;
        // A FFmpeg that finished owes no more reports.
        let reports_until = match log.reports.back() {
            Some(last) if log.finished => last.at,
            _ => now,
        };

        let report_times: Vec<Instant> = log.reports.iter().map(|report| report.at).collect();
        let report_gap = covering_gap(&report_times, start, ended_at, reports_until);
        // FFmpeg prints its stats line (`elapsed=`) just before the report.
        // Stopped between the two, the first report after the gap still
        // carries the old clock and the jump shows on the next one.
        let ffmpeg_clock_gap = report_gap.and_then(|CoveringGap { index, .. }| {
            let clock = |index: usize| log.reports.get(index).and_then(|report| report.elapsed);
            [index, index + 1]
                .into_iter()
                .filter_map(|index| Some(clock(index + 1)?.saturating_sub(clock(index)?)))
                .max()
        });
        let mut advances = Vec::new();
        let mut newest = None;
        for report in &log.reports {
            if let Some(media) = report.media
                && newest.is_none_or(|seen| media > seen)
            {
                newest = Some(media);
                advances.push(report.at);
            }
        }
        let output_still = covering_gap(&advances, start, ended_at, reports_until);
        let covers = |gap: CoveringGap| gap.overlap >= half && gap.span.duration() >= MIN_COVER;
        // A track that explains the stall wins over one that covers more of
        // it in a gap too short to mean anything; that one is only shown.
        let video = log
            .video
            .iter()
            .filter_map(|(track, entries)| {
                let times: Vec<Instant> = entries.writes.iter().map(|entry| entry.0).collect();
                let covering = covering_gap(&times, start, ended_at, now)?;
                let span = covering.span;
                let midpoint = span.from + span.duration() / 2;
                let (submitted, submitted_early, max_pending) = entries
                    .submits
                    .iter()
                    .filter(|(at, _)| *at > span.from && *at < span.to)
                    .fold(
                        (0_u32, 0_u32, 0_u32),
                        |(count, early, max), &(at, pending)| {
                            (
                                count.saturating_add(1),
                                early.saturating_add(u32::from(at <= midpoint)),
                                max.max(pending),
                            )
                        },
                    );
                let behind_schedule = entries
                    .writes
                    .iter()
                    .filter(|(at, _)| *at >= span.from && *at <= span.to)
                    .filter_map(|entry| entry.1)
                    .max();
                Some((
                    covering,
                    VideoGap {
                        track,
                        gap: span.duration(),
                        submitted,
                        submitted_early,
                        max_pending,
                        behind_schedule,
                    },
                ))
            })
            .max_by_key(|(covering, _)| (covers(*covering), covering.rank()));

        // A bus that did not run was not waiting on FFmpeg, even when the
        // pause caught it inside a write.
        let cause = if unwatched >= half || write_wait < half {
            StallCause::AudioThreadLate
        } else if report_gap.is_none() && video.is_none() {
            StallCause::NoEvidence
        } else if report_gap.is_some_and(covers)
            && ffmpeg_clock_gap.is_none_or(|gap| gap >= half.max(MIN_COVER))
        {
            StallCause::FfmpegNotRunning
        } else if let Some((_, video)) = video.filter(|(covering, _)| covers(*covering)) {
            // Capture that resumes hands the encoder a frame just before the
            // video comes back; an encoder that held frames took them all along.
            if video.submitted_early > 0 {
                StallCause::EncoderHeldVideo
            } else {
                StallCause::NoVideoFrames
            }
        } else if output_still.is_some_and(covers) {
            if video.is_some() {
                StallCause::OutputStalled
            } else {
                StallCause::OutputStalledVideoUntracked
            }
        } else {
            StallCause::Undetermined
        };
        StallExplanation {
            cause,
            duration,
            write_wait,
            unwatched,
            report_gap: report_gap.map(|gap| gap.span.duration()),
            ffmpeg_clock_gap,
            output_still: output_still.map(|gap| gap.span.duration()),
            video: video.map(|(_, video)| video),
        }
    }
}

fn push_bounded<T>(entries: &mut VecDeque<T>, entry: T, at: Instant, time: impl Fn(&T) -> Instant) {
    entries.push_back(entry);
    let oldest = at.checked_sub(HISTORY);
    while entries.len() > MAX_ENTRIES
        || entries
            .front()
            .zip(oldest)
            .is_some_and(|(front, oldest)| time(front) < oldest)
    {
        entries.pop_front();
    }
}

/// `elapsed=H:MM:SS.cc` from FFmpeg's stats line: its own wall clock.
fn stats_elapsed(segment: &str) -> Option<Duration> {
    let value = segment
        .split_once("elapsed=")?
        .1
        .split_whitespace()
        .next()?;
    let mut parts = value.split(':');
    let hours: u64 = parts.next()?.parse().ok()?;
    let minutes: u64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let minutes = hours.checked_mul(60)?.checked_add(minutes)?;
    Duration::from_secs(minutes.checked_mul(60)?)
        .checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    from: Instant,
    to: Instant,
}

impl Span {
    fn duration(self) -> Duration {
        self.to.saturating_duration_since(self.from)
    }
}

/// One gap between signals, and how much of a stall it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CoveringGap {
    /// The entry that opens the gap.
    index: usize,
    span: Span,
    overlap: Duration,
}

impl CoveringGap {
    /// The gap that covers most of the stall wins; of equals, the longest.
    fn rank(&self) -> (Duration, Duration) {
        (self.overlap, self.span.duration())
    }
}

/// The gap between consecutive `times` (oldest first), or from the last one
/// to `now`, that covers most of `[start, end]`. Its whole length does not
/// rank it: a gap that only touches the stall, such as the one a report just
/// before `end` leaves open, says nothing about it.
fn covering_gap(
    times: &[Instant],
    start: Instant,
    end: Instant,
    now: Instant,
) -> Option<CoveringGap> {
    let mut best: Option<CoveringGap> = None;
    for (index, &from) in times.iter().enumerate() {
        let to = times.get(index + 1).copied().unwrap_or(now.max(from));
        let gap = CoveringGap {
            index,
            span: Span { from, to },
            overlap: to.min(end).saturating_duration_since(from.max(start)),
        };
        if from < end && to > start && best.is_none_or(|best| gap.rank() > best.rank()) {
            best = Some(gap);
        }
    }
    best
}

/// What the session audio bus saw of a stall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct BusSide {
    /// How long its PCM writes waited on FFmpeg, all together.
    pub(crate) write_wait: Duration,
    /// How long it did not run at all (this computer paused or starved the
    /// whole backend).
    pub(crate) unwatched: Duration,
}

/// What covered one output stall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StallCause {
    /// The bus spent little of the stall waiting on FFmpeg, or did not run at
    /// all: its own thread ran late.
    AudioThreadLate,
    /// FFmpeg sent no progress report for the stall, and its own clock
    /// jumped too (or is unknown, no later report having come): the process
    /// did not run.
    FfmpegNotRunning,
    /// No encoded video reached FFmpeg while the encoder took frames.
    EncoderHeldVideo,
    /// No encoded video reached FFmpeg, and no frame reached the encoder.
    NoVideoFrames,
    /// FFmpeg ran and the video reached it, but its output time stood still.
    OutputStalled,
    /// FFmpeg ran but its output time stood still; this video path records
    /// no writes, so it was either a late video input or a blocked output.
    OutputStalledVideoUntracked,
    /// No signal covered the stall.
    Undetermined,
    /// Nothing was recorded for the session: no FFmpeg report and no video
    /// write in the window.
    NoEvidence,
}

impl StallCause {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AudioThreadLate => "audio-thread-late",
            Self::FfmpegNotRunning => "ffmpeg-not-running",
            Self::EncoderHeldVideo => "encoder-held-video",
            Self::NoVideoFrames => "no-video-frames",
            Self::OutputStalled => "output-stalled",
            Self::OutputStalledVideoUntracked => "output-stalled-video-untracked",
            Self::Undetermined => "undetermined",
            Self::NoEvidence => "no-evidence",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoGap {
    pub(crate) track: &'static str,
    pub(crate) gap: Duration,
    /// Frames handed to the encoder during the gap.
    pub(crate) submitted: u32,
    /// Those handed over in its first half.
    pub(crate) submitted_early: u32,
    /// The most frames the encoder held during the gap.
    pub(crate) max_pending: u32,
    /// How far behind its schedule the newest encoded frame was when the
    /// video came back.
    pub(crate) behind_schedule: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StallExplanation {
    pub(crate) cause: StallCause,
    pub(crate) duration: Duration,
    pub(crate) write_wait: Duration,
    /// How long the bus did not run at all.
    pub(crate) unwatched: Duration,
    /// The longest wait between FFmpeg's progress reports.
    pub(crate) report_gap: Option<Duration>,
    /// FFmpeg's own clock across that wait.
    pub(crate) ffmpeg_clock_gap: Option<Duration>,
    /// The longest time FFmpeg's output time stood still.
    pub(crate) output_still: Option<Duration>,
    /// The video input that waited longest for encoded video.
    pub(crate) video: Option<VideoGap>,
}

impl StallExplanation {
    /// One sentence and the numbers behind it, for the session log.
    pub(crate) fn log_text(&self) -> String {
        let seconds = |duration: Duration| duration.as_secs_f64();
        let sentence = match self.cause {
            StallCause::AudioThreadLate if self.unwatched >= self.duration / 2 => {
                format!(
                    "Videorc itself did not run for {:.1} s of the {:.1} s: this computer paused or starved the whole app.",
                    seconds(self.unwatched),
                    seconds(self.duration)
                )
            }
            StallCause::AudioThreadLate => format!(
                "Videorc's audio thread ran late: it waited on FFmpeg for only {:.1} s of the {:.1} s, so this computer kept Videorc itself from running.",
                seconds(self.write_wait),
                seconds(self.duration)
            ),
            StallCause::FfmpegNotRunning if self.ffmpeg_clock_gap.is_none() => format!(
                "FFmpeg most likely did not run: it sent no progress report for {:.1} s and none since that shows its own clock.",
                seconds(self.report_gap.unwrap_or_default())
            ),
            StallCause::FfmpegNotRunning => format!(
                "FFmpeg itself did not run for {:.1} s: it sent no progress report, so it was starved of CPU or suspended.",
                seconds(self.report_gap.unwrap_or_default())
            ),
            StallCause::EncoderHeldVideo | StallCause::NoVideoFrames => {
                let video = self.video.unwrap_or(VideoGap {
                    track: "video",
                    gap: Duration::ZERO,
                    submitted: 0,
                    submitted_early: 0,
                    max_pending: 0,
                    behind_schedule: None,
                });
                if self.cause == StallCause::EncoderHeldVideo {
                    format!(
                        "The {} video reached FFmpeg {:.1} s late: the encoder took {} frames in that time but wrote none out.",
                        video.track,
                        seconds(video.gap),
                        video.submitted
                    )
                } else {
                    format!(
                        "The {} video reached FFmpeg {:.1} s late: no new frame reached the encoder in that time, so capture or compositing stopped.",
                        video.track,
                        seconds(video.gap)
                    )
                }
            }
            StallCause::OutputStalled => format!(
                "FFmpeg ran and the video reached it on time, but its output time stood still for {:.1} s: a blocked write, or an input Videorc does not track.",
                seconds(self.output_still.unwrap_or_default())
            ),
            StallCause::OutputStalledVideoUntracked => format!(
                "FFmpeg ran, but its output time stood still for {:.1} s; this video path does not record its writes, so the video arrived late or a write was blocked.",
                seconds(self.output_still.unwrap_or_default())
            ),
            StallCause::Undetermined => "No single cause covered it: FFmpeg kept reporting, its output time moved and the video kept arriving.".to_string(),
            StallCause::NoEvidence => "Unknown: nothing was recorded about FFmpeg or the video for this stall.".to_string(),
        };
        let ms = |duration: Option<Duration>| {
            duration.map_or_else(|| "n/a".to_string(), |d| format!("{} ms", d.as_millis()))
        };
        let video = self.video.map_or_else(
            || "video writes not recorded".to_string(),
            |video| {
                format!(
                    "{} video gap {} ms, {} frames submitted, up to {} pending, encoded {} behind schedule",
                    video.track,
                    video.gap.as_millis(),
                    video.submitted,
                    video.max_pending,
                    ms(video.behind_schedule)
                )
            },
        );
        format!(
            "Why ({}): {sentence} [Videorc did not run {} ms; audio write waited {} ms; FFmpeg report gap {}, its own clock {}; output time still {}; {video}]",
            self.cause.as_str(),
            self.unwatched.as_millis(),
            self.write_wait.as_millis(),
            ms(self.report_gap),
            ms(self.ffmpeg_clock_gap),
            ms(self.output_still),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Duration = Duration::from_millis(500);

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// FFmpeg's report pair: the stats line, then the progress block.
    fn report(evidence: &StallEvidence, at: Instant, media: Duration, elapsed: Duration) {
        let total = elapsed.as_secs_f64();
        let stats = format!(
            "frame=  30 fps=30 q=-1.0 size=N/A time=00:00:01.00 bitrate=N/A speed=1x elapsed={}:{:02}:{:05.2}    ",
            (total / 3_600.0) as u64,
            ((total / 60.0) as u64) % 60,
            total % 60.0
        );
        evidence.observe_ffmpeg_line_at(&stats, at);
        evidence.observe_ffmpeg_line_at(&format!("out_time_us={}", media.as_micros()), at);
        evidence.observe_ffmpeg_line_at("progress=continue", at);
    }

    /// A 12 s session: FFmpeg reports every 500 ms, the record encoder takes
    /// and writes a frame every 33 ms. `fault` shapes the 8–10 s window.
    fn session(fault: Fault) -> (StallEvidence, Instant) {
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        let in_fault = |at: Duration| at >= ms(8_000) && at < ms(10_000);
        let mut media = Duration::ZERO;
        let mut at = Duration::ZERO;
        while at <= ms(12_000) {
            let running = !(fault == Fault::Suspended && in_fault(at));
            if running {
                if !(matches!(fault, Fault::VideoHeld | Fault::OutputBlocked) && in_fault(at)) {
                    media = at.saturating_sub(ms(200));
                }
                report(&evidence, t0 + at, media, at);
            }
            at += PERIOD;
        }
        let mut at = Duration::ZERO;
        while at <= ms(12_000) {
            if !(fault == Fault::NoFrames && in_fault(at)) {
                evidence.video_submitted_at("record", 2, t0 + at);
            }
            let held = matches!(fault, Fault::VideoHeld | Fault::NoFrames) && in_fault(at);
            if !held {
                let behind = if fault == Fault::VideoHeld && at >= ms(10_000) && at < ms(10_100) {
                    ms(2_030)
                } else {
                    ms(40)
                };
                evidence.video_written_at("record", Some(behind), t0 + at);
            }
            at += ms(33);
        }
        (evidence, t0)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Fault {
        None,
        VideoHeld,
        NoFrames,
        Suspended,
        OutputBlocked,
    }

    fn explain(evidence: &StallEvidence, t0: Instant, write_wait: Duration) -> StallExplanation {
        explain_paused(evidence, t0, write_wait, Duration::ZERO)
    }

    fn explain_paused(
        evidence: &StallEvidence,
        t0: Instant,
        write_wait: Duration,
        unwatched: Duration,
    ) -> StallExplanation {
        evidence.explain(
            t0 + ms(10_100),
            ms(2_000),
            BusSide {
                write_wait,
                unwatched,
            },
            t0 + ms(11_000),
        )
    }

    fn bus_waited(write_wait: Duration) -> BusSide {
        BusSide {
            write_wait,
            unwatched: Duration::ZERO,
        }
    }

    #[test]
    fn a_held_encoder_is_named_with_the_frames_it_took() {
        let (evidence, t0) = session(Fault::VideoHeld);
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.cause, StallCause::EncoderHeldVideo);
        let video = explanation.video.expect("a video track");
        assert_eq!(video.track, "record");
        assert!(video.gap >= ms(2_000) && video.gap < ms(2_100), "{video:?}");
        assert!(video.submitted >= 60, "{video:?}");
        assert_eq!(video.behind_schedule, Some(ms(2_030)));
        assert!(explanation.report_gap.unwrap() <= PERIOD);
        assert!(explanation.output_still.unwrap() >= ms(2_000));
        let text = explanation.log_text();
        assert!(
            text.starts_with("Why (encoder-held-video): The record video reached FFmpeg 2."),
            "{text}"
        );
        assert!(text.contains("encoded 2030 ms behind schedule"), "{text}");
    }

    #[test]
    fn no_frames_at_the_encoder_points_at_capture_or_compositing() {
        let (evidence, t0) = session(Fault::NoFrames);
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.cause, StallCause::NoVideoFrames);
        assert_eq!(explanation.video.unwrap().submitted, 0);
    }

    #[test]
    fn a_suspended_ffmpeg_is_named_from_its_report_gap_and_its_own_clock() {
        let (evidence, t0) = session(Fault::Suspended);
        let explanation = explain(&evidence, t0, ms(1_950));
        assert_eq!(explanation.cause, StallCause::FfmpegNotRunning);
        assert_eq!(explanation.report_gap, Some(ms(2_500)));
        assert_eq!(explanation.ffmpeg_clock_gap, Some(ms(2_500)));
        // The 16 MiB pipe hid it from the video writer.
        assert!(explanation.video.unwrap().gap < ms(100));
    }

    /// FFmpeg reports every 500 ms from 0 to `last` by both clocks, its
    /// output time 200 ms behind.
    fn reports_until(evidence: &StallEvidence, t0: Instant, from: Duration, last: Duration) {
        let mut at = from;
        while at <= last {
            report(evidence, t0 + at, at.saturating_sub(ms(200)), at);
            at += PERIOD;
        }
    }

    /// A clock read from `elapsed=` (hundredths, through an `f64`).
    fn assert_clock(gap: Option<Duration>, expected: Duration) {
        let gap = gap.expect("a clock gap");
        assert!(gap.abs_diff(expected) < ms(2), "{gap:?} != {expected:?}");
    }

    #[test]
    fn a_ffmpeg_stopped_between_its_stats_line_and_report_shows_its_clock_one_report_later() {
        // Suspended from 8.2 s to 10.2 s, after the stats line of its 8.5 s
        // report but before the report: that report arrives at 10.2 s with
        // the old clock, and the next one carries the jump.
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        reports_until(&evidence, t0, Duration::ZERO, ms(8_000));
        report(&evidence, t0 + ms(10_200), ms(8_300), ms(8_500));
        reports_until(&evidence, t0, ms(10_300), ms(12_000));
        for step in 0..=360_u64 {
            evidence.video_submitted_at("record", 2, t0 + ms(step * 33));
            evidence.video_written_at("record", Some(ms(40)), t0 + ms(step * 33));
        }
        let explanation = explain(&evidence, t0, ms(1_950));
        assert_eq!(explanation.report_gap, Some(ms(2_200)));
        assert_clock(explanation.ffmpeg_clock_gap, ms(1_800));
        assert_eq!(explanation.cause, StallCause::FfmpegNotRunning);
    }

    /// A start 12.15 s ago, so a stall that ended at 12.1 s just ended.
    fn started_12_15_s_ago() -> Instant {
        Instant::now()
            .checked_sub(ms(12_150))
            .expect("a clock that has run 12 s")
    }

    #[tokio::test(start_paused = true)]
    async fn an_explanation_waits_for_ffmpeg_to_report_past_the_stall() {
        // FFmpeg stopped after its 10 s report; the stall ends as it drains
        // the FIFO, a moment before its next report. Explained at once the
        // gap is open and FFmpeg's clock across it unknown; waited for, the
        // jump is read.
        let t0 = started_12_15_s_ago();
        let evidence = StallEvidence::default();
        reports_until(&evidence, t0, Duration::ZERO, ms(10_000));
        let ended_at = t0 + ms(12_100);
        let open = evidence.explain(ended_at, ms(2_000), bus_waited(ms(1_950)), t0 + ms(12_150));
        assert_eq!(open.report_gap, Some(ms(2_150)));
        assert_eq!(open.ffmpeg_clock_gap, None);

        report(&evidence, t0 + ms(12_200), ms(10_000), ms(12_200));
        assert!(!evidence.reported_past(ended_at));
        report(&evidence, t0 + ms(12_700), ms(12_500), ms(12_700));
        assert!(evidence.reported_past(ended_at));
        let waited = tokio::time::Instant::now();
        let closed = evidence
            .explain_when_reported(ended_at, ms(2_000), bus_waited(ms(1_950)))
            .await;
        assert_eq!(waited.elapsed(), Duration::ZERO);
        assert_eq!(closed.report_gap, Some(ms(2_200)));
        assert_clock(closed.ffmpeg_clock_gap, ms(2_200));
        assert_eq!(closed.cause, StallCause::FfmpegNotRunning);
    }

    #[tokio::test(start_paused = true)]
    async fn an_explanation_stops_waiting_for_a_ffmpeg_that_never_reports() {
        let t0 = started_12_15_s_ago();
        let evidence = StallEvidence::default();
        reports_until(&evidence, t0, Duration::ZERO, ms(10_000));
        let waited = tokio::time::Instant::now();
        let explanation = evidence
            .explain_when_reported(t0 + ms(12_100), ms(2_000), bus_waited(ms(1_950)))
            .await;
        assert!(waited.elapsed() >= REPORT_WAIT, "{:?}", waited.elapsed());
        assert!(
            waited.elapsed() < REPORT_WAIT + ms(200),
            "{:?}",
            waited.elapsed()
        );
        assert_eq!(explanation.cause, StallCause::FfmpegNotRunning);
        assert_eq!(explanation.ffmpeg_clock_gap, None);
        assert!(explanation.report_gap.unwrap() >= ms(2_150));
    }

    #[test]
    fn reports_read_late_while_ffmpeg_kept_its_clock_are_not_a_stopped_ffmpeg() {
        // Videorc's reader ran late: four reports arrive in one burst after
        // 2.5 s, but FFmpeg printed them on time by its own clock.
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        for step in 0..=24_u64 {
            let printed = ms(step * 500);
            let arrived = if (17..=20).contains(&step) {
                ms(10_500)
            } else {
                printed
            };
            report(&evidence, t0 + arrived, printed, printed);
        }
        for step in 0..=360_u64 {
            evidence.video_submitted_at("record", 2, t0 + ms(step * 33));
            evidence.video_written_at("record", Some(ms(40)), t0 + ms(step * 33));
        }
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.report_gap, Some(ms(2_500)));
        assert_eq!(explanation.ffmpeg_clock_gap, Some(ms(500)));
        assert_ne!(explanation.cause, StallCause::FfmpegNotRunning);
    }

    #[test]
    fn a_blocked_output_is_named_when_video_and_reports_kept_coming() {
        let (evidence, t0) = session(Fault::OutputBlocked);
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.cause, StallCause::OutputStalled);
        assert!(explanation.output_still.unwrap() >= ms(2_000));
    }

    #[test]
    fn a_path_without_video_writes_says_so() {
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        let mut at = Duration::ZERO;
        while at <= ms(12_000) {
            let media = if at >= ms(8_000) && at < ms(10_000) {
                ms(7_800)
            } else {
                at
            };
            report(&evidence, t0 + at, media, at);
            at += PERIOD;
        }
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.cause, StallCause::OutputStalledVideoUntracked);
        assert!(explanation.log_text().contains("video writes not recorded"));
    }

    #[test]
    fn a_bus_that_hardly_waited_was_late_itself() {
        let (evidence, t0) = session(Fault::None);
        let explanation = explain(&evidence, t0, ms(120));
        assert_eq!(explanation.cause, StallCause::AudioThreadLate);
        assert!(
            explanation
                .log_text()
                .contains("it waited on FFmpeg for only 0.1 s of the 2.0 s")
        );
    }

    #[test]
    fn a_backend_that_did_not_run_is_named_even_when_the_pause_caught_a_write() {
        // Issue #3214: the whole backend stopped for the stall, the D3D11
        // writer with it (so no video reached FFmpeg), while the bus was
        // inside a write that then counted the pause as a wait.
        let (evidence, t0) = session(Fault::NoFrames);
        let explanation = explain_paused(&evidence, t0, ms(1_900), ms(2_000));
        assert_eq!(explanation.cause, StallCause::AudioThreadLate);
        assert_eq!(explanation.unwatched, ms(2_000));
        let text = explanation.log_text();
        assert!(
            text.starts_with(
                "Why (audio-thread-late): Videorc itself did not run for 2.0 s of the 2.0 s: this computer paused or starved the whole app. [Videorc did not run 2000 ms; audio write waited 1900 ms;"
            ),
            "{text}"
        );
        // A short pause inside a stall FFmpeg covered names FFmpeg.
        assert_eq!(
            explain_paused(&evidence, t0, ms(1_900), ms(300)).cause,
            StallCause::NoVideoFrames
        );
    }

    #[test]
    fn a_session_with_nothing_recorded_says_so() {
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        let explanation = explain(&evidence, t0, ms(1_900));
        assert_eq!(explanation.cause, StallCause::NoEvidence);
        assert!(
            explanation
                .log_text()
                .starts_with("Why (no-evidence): Unknown")
        );
    }

    #[test]
    fn a_stall_nothing_covered_is_undetermined() {
        let (evidence, t0) = session(Fault::None);
        assert_eq!(
            explain(&evidence, t0, ms(1_900)).cause,
            StallCause::Undetermined
        );
    }

    /// The newest report lands just before the stall ends and FFmpeg sends no
    /// other one; the wait for more leaves a 2 s gap open that only touches
    /// the stall. FFmpeg reported all through it, so the video is named.
    #[test]
    fn a_gap_that_only_touches_the_stall_does_not_explain_it() {
        let t0 = Instant::now();
        let evidence = StallEvidence::default();
        reports_until(&evidence, t0, Duration::ZERO, ms(12_000));
        for step in 0..=363_u64 {
            let at = ms(step * 33);
            evidence.video_submitted_at("record", 2, t0 + at);
            // Written until 10.1 s, then again as the stall ends.
            if at <= ms(10_100) || at >= ms(11_950) {
                evidence.video_written_at("record", Some(ms(40)), t0 + at);
            }
        }
        let ended_at = t0 + ms(12_100);
        let explanation = evidence.explain(
            ended_at,
            ms(2_000),
            bus_waited(ms(1_900)),
            ended_at + REPORT_WAIT,
        );
        assert_eq!(explanation.report_gap, Some(PERIOD));
        assert_eq!(explanation.cause, StallCause::EncoderHeldVideo);
        assert!(explanation.video.unwrap().gap < ms(2_000));
    }

    #[test]
    fn the_video_that_covers_the_stall_is_named_not_the_longest_gap() {
        // The stream leg ended for good as the stall did.
        let (evidence, t0) = session(Fault::VideoHeld);
        for step in 0..=305_u64 {
            evidence.video_submitted_at("stream", 1, t0 + ms(step * 33));
            evidence.video_written_at("stream", Some(ms(40)), t0 + ms(step * 33));
        }
        let explanation = evidence.explain(
            t0 + ms(10_100),
            ms(2_000),
            bus_waited(ms(1_900)),
            t0 + ms(16_000),
        );
        assert_eq!(explanation.cause, StallCause::EncoderHeldVideo);
        assert_eq!(explanation.video.unwrap().track, "record");
    }

    #[test]
    fn a_track_whose_gap_explains_the_stall_wins_over_a_longer_overlap() {
        // A 1 s stall from 9 s to 10 s. The record video stopped for 600 ms
        // inside it, too short to mean anything; the stream video stopped for
        // 1.1 s, half of it before the stall.
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        reports_until(&evidence, t0, Duration::ZERO, ms(12_000));
        for step in 0..=1_200_u64 {
            let at = ms(step * 10);
            for (track, from, to) in [("record", 9_200, 9_800), ("stream", 8_400, 9_500)] {
                evidence.video_submitted_at(track, 2, t0 + at);
                if at <= ms(from) || at >= ms(to) {
                    evidence.video_written_at(track, Some(ms(40)), t0 + at);
                }
            }
        }
        let explanation = evidence.explain(
            t0 + ms(10_000),
            ms(1_000),
            bus_waited(ms(950)),
            t0 + ms(12_000),
        );
        assert_eq!(explanation.cause, StallCause::EncoderHeldVideo);
        let video = explanation.video.expect("a video track");
        assert_eq!((video.track, video.gap), ("stream", ms(1_100)));
    }

    #[test]
    fn a_short_stall_spent_waiting_on_ffmpeg_is_not_a_late_audio_thread() {
        let (evidence, t0) = session(Fault::VideoHeld);
        let explanation = evidence.explain(
            t0 + ms(9_600),
            ms(600),
            bus_waited(ms(550)),
            t0 + ms(11_000),
        );
        assert_eq!(explanation.cause, StallCause::EncoderHeldVideo);
    }

    #[tokio::test(start_paused = true)]
    async fn a_finished_ffmpeg_is_not_waited_for_and_owes_no_reports() {
        let t0 = started_12_15_s_ago();
        let evidence = StallEvidence::default();
        reports_until(&evidence, t0, Duration::ZERO, ms(10_500));
        evidence.observe_ffmpeg_line_at("progress=end", t0 + ms(10_600));
        let waited_from = tokio::time::Instant::now();
        let explanation = evidence
            .explain_when_reported(t0 + ms(12_100), ms(2_000), bus_waited(ms(1_950)))
            .await;
        assert_eq!(waited_from.elapsed(), Duration::ZERO);
        assert_ne!(explanation.cause, StallCause::FfmpegNotRunning);
    }

    #[test]
    fn a_stall_still_open_at_the_explanation_counts_up_to_now() {
        // FFmpeg has not reported again since the fault began.
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        for step in 0..=16_u64 {
            report(
                &evidence,
                t0 + ms(step * 500),
                ms(step * 500),
                ms(step * 500),
            );
        }
        let explanation = evidence.explain(
            t0 + ms(10_100),
            ms(2_000),
            bus_waited(ms(1_900)),
            t0 + ms(11_000),
        );
        assert_eq!(explanation.report_gap, Some(ms(3_000)));
        // No report after the gap, so FFmpeg's own clock across it is unknown.
        assert_eq!(explanation.ffmpeg_clock_gap, None);
        assert_eq!(explanation.cause, StallCause::FfmpegNotRunning);
        let text = explanation.log_text();
        assert!(
            text.starts_with("Why (ffmpeg-not-running): FFmpeg most likely did not run:"),
            "{text}"
        );
    }

    #[test]
    fn stats_elapsed_reads_ffmpeg_8_stats_lines() {
        assert_eq!(
            stats_elapsed(
                "frame=   30 fps=0.0 q=-0.0 size=N/A time=00:00:01.00 bitrate=N/A speed=1.95x elapsed=0:00:00.51    "
            ),
            Some(ms(510))
        );
        assert_eq!(
            stats_elapsed("elapsed=1:02:03.25"),
            Some(Duration::from_secs(3_723) + ms(250))
        );
        assert_eq!(stats_elapsed("out_time_us=1000000"), None);
        assert_eq!(stats_elapsed("elapsed=N/A"), None);
        assert_eq!(stats_elapsed("elapsed=0:00:-1.0"), None);
        assert_eq!(stats_elapsed("elapsed=0:00:1e300"), None);
        assert_eq!(stats_elapsed("elapsed=18446744073709551615:00:00.00"), None);
    }

    #[test]
    fn a_stats_line_sharing_a_read_with_its_report_still_pairs() {
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        evidence.observe_ffmpeg_line_at(
            "frame=30 fps=0 speed=1x elapsed=0:00:01.00    \rframe=30",
            t0,
        );
        evidence.observe_ffmpeg_line_at("out_time_us=800000", t0);
        evidence.observe_ffmpeg_line_at("progress=continue", t0);
        let log = evidence.lock();
        let report = log.reports.back().copied().expect("one report");
        assert_eq!(report.media, Some(ms(800)));
        assert_eq!(report.elapsed, Some(ms(1_000)));
    }

    #[test]
    fn histories_keep_one_minute() {
        let evidence = StallEvidence::default();
        let t0 = Instant::now();
        for step in 0..200_u64 {
            evidence.video_written_at("record", None, t0 + Duration::from_secs(step));
        }
        let log = evidence.lock();
        let writes = &log.video["record"].writes;
        assert_eq!(writes.len(), 61);
        assert_eq!(writes.front().unwrap().0, t0 + Duration::from_secs(139));
    }

    #[test]
    fn a_session_entry_lives_while_held_and_goes_once_released() {
        let id = "output-stall-cause-test-session";
        let first = for_session(id);
        let again = for_session(id);
        assert!(Arc::ptr_eq(&first, &again));
        drop(first);
        drop(again);
        // The next call prunes it, then makes a fresh one.
        let _other = for_session("output-stall-cause-test-other");
        assert!(
            !SESSIONS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains_key(id)
        );
    }
}

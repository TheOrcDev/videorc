//! Plan 268 V2: a video takeover playing.
//!
//! - **One clock.** A play starts at one instant, `started_at`. The picture
//!   shows frame `floor((now − started_at) × fps)`; the sound is placed on
//!   the session bus at the sample of the same instant (V3, through the
//!   soundboard's player), so the muxers date both the same.
//! - **The picture.** One thread runs the bundled FFmpeg: constant-rate BGRA
//!   on a pipe (`-r <fps>`, so frame *n* is at *n / fps*), scaled to fit the
//!   canvas (never enlarged, even sides). It reads a frame, waits for its
//!   time, and publishes it into [`TakeoverFrames`]; a frame already two
//!   intervals late is dropped, never played behind. FFmpeg decodes ahead
//!   of real time and the pipe holds it back.
//! - **Into the compositor.** `CompositorRenderCache` asks
//!   [`TakeoverFrames::latest_for`] each tick; a frame stands in for the
//!   takeover's still with its own revision, so every render path re-uploads
//!   it. Until the first frame arrives the still (the first frame) shows.
//! - **The end.** At the last frame the player reports [`PlayerEvent::Ended`]
//!   and the backend takes the takeover off; with Loop it plays again from
//!   frame 0 at the exact end of the last pass ([`PlayerEvent::PassStarted`]
//!   restarts the sound at that instant).
//! - **Stop** sets a flag the thread reads between frames (within one frame
//!   interval); the thread kills and reaps its own FFmpeg (never a pattern
//!   kill) and the slot is cleared at once.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::protocol::{ScreenPlayback, StreamScreen};

/// One decoded frame of the video takeover on air.
#[derive(Debug)]
pub(crate) struct TakeoverFrame {
    pub screen_id: String,
    /// Straight BGRA, `width × height × 4`.
    pub bgra: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Unique for every frame, in a range the cached stills never reach, so
    /// a keyed GPU texture is never reused for another picture.
    pub revision: u64,
}

/// Moving-takeover revisions start here; still revisions count up from 1.
const FRAME_REVISION_BASE: u64 = 1 << 48;

/// The latest frame of the video takeover on air (latest wins), read by the
/// compositor each tick under a short mutex. Shared through `AppState` and
/// the compositor runtime.
#[derive(Debug)]
pub(crate) struct TakeoverFrames {
    slot: StdMutex<Option<Arc<TakeoverFrame>>>,
    /// The play whose frames may land; a stopped play's late frame is
    /// dropped.
    generation: AtomicU64,
    next_revision: AtomicU64,
}

impl Default for TakeoverFrames {
    fn default() -> Self {
        Self {
            slot: StdMutex::new(None),
            generation: AtomicU64::new(0),
            next_revision: AtomicU64::new(FRAME_REVISION_BASE),
        }
    }
}

impl TakeoverFrames {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<TakeoverFrame>>> {
        self.slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The frame for this takeover, if one is playing.
    pub(crate) fn latest_for(&self, screen_id: &str) -> Option<Arc<TakeoverFrame>> {
        self.lock()
            .as_ref()
            .filter(|frame| frame.screen_id == screen_id)
            .cloned()
    }

    /// A new play: frames from older plays stop landing, and the slot is
    /// empty until the first frame. (A countdown is a play too.)
    pub(crate) fn begin(&self) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *self.lock() = None;
        generation
    }

    /// Stop: the still shows again from the next tick.
    fn end(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.lock() = None;
    }

    pub(crate) fn publish(
        &self,
        generation: u64,
        screen_id: &str,
        bgra: Vec<u8>,
        width: u32,
        height: u32,
    ) -> bool {
        self.publish_recycling(generation, screen_id, bgra, width, height)
            .is_some()
    }

    /// Publishes a frame and hands back the frame it replaced as a buffer to
    /// read the next one into, when nothing else holds it any more (review
    /// fix: no new 8 to 33 MB allocation per frame). `None` when this play's
    /// frames no longer land.
    pub(crate) fn publish_recycling(
        &self,
        generation: u64,
        screen_id: &str,
        bgra: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Option<Option<Vec<u8>>> {
        let mut slot = self.lock();
        if self.generation.load(Ordering::Acquire) != generation {
            return None;
        }
        let revision = self.next_revision.fetch_add(1, Ordering::AcqRel);
        let previous = slot.replace(Arc::new(TakeoverFrame {
            screen_id: screen_id.to_string(),
            bgra: Arc::new(bgra),
            width,
            height,
            revision,
        }));
        drop(slot);
        Some(
            previous
                .and_then(|frame| Arc::try_unwrap(frame).ok())
                .and_then(|frame| Arc::try_unwrap(frame.bgra).ok()),
        )
    }

    #[cfg(test)]
    pub(crate) fn publish_for_test(&self, screen_id: &str, bgra: Vec<u8>, width: u32, height: u32) {
        let generation = self.generation.load(Ordering::Acquire);
        self.publish(generation, screen_id, bgra, width, height);
    }
}

/// The frame due `elapsed` after the start at `fps_milli / 1000` frames per
/// second (the inverse of [`frame_time`], pinned by its tests).
#[cfg(test)]
pub(crate) fn frame_due(elapsed: Duration, fps_milli: u32) -> u64 {
    (elapsed.as_nanos() * u128::from(fps_milli) / 1_000_000_000_000) as u64
}

/// When frame `index` is due after the start.
pub(crate) fn frame_time(index: u64, fps_milli: u32) -> Duration {
    // Rounded up, so a frame's own time is always due as that frame.
    let fps_milli = u128::from(fps_milli.max(1));
    Duration::from_nanos((u128::from(index) * 1_000_000_000_000).div_ceil(fps_milli) as u64)
}

/// The decode size: the video fitted inside the canvas, never enlarged,
/// with even sides (FFmpeg's scalers and every upload path like them).
pub(crate) fn fit_size(source: (u32, u32), canvas: (u32, u32)) -> (u32, u32) {
    let (sw, sh) = (source.0.max(2), source.1.max(2));
    let (cw, ch) = (canvas.0.max(2), canvas.1.max(2));
    let scale = (f64::from(cw) / f64::from(sw))
        .min(f64::from(ch) / f64::from(sh))
        .min(1.0);
    let even = |value: f64| ((value.round() as u32) / 2 * 2).max(2);
    (even(f64::from(sw) * scale), even(f64::from(sh) * scale))
}

/// What the player tells the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlayerEvent {
    /// A pass began at this instant: frame 0 is due now (V3 places the
    /// sound here). The first pass reports the press instant.
    PassStarted { generation: u64, at: Instant },
    /// Where the play is, four times a second.
    Position(ScreenPlayback),
    /// The last frame of a non-looping play was shown.
    Ended { generation: u64, screen_id: String },
    /// FFmpeg failed before the end: the still holds, and the backend
    /// takes the takeover off at the video's length.
    Failed {
        generation: u64,
        screen_id: String,
        reason: String,
    },
}

pub(crate) type PlayerSink = Arc<dyn Fn(PlayerEvent) + Send + Sync>;

/// What one play needs.
#[derive(Clone)]
pub(crate) struct PlayRequest {
    pub screen_id: String,
    pub file_path: String,
    pub ffmpeg_path: String,
    pub source_size: (u32, u32),
    pub canvas: (u32, u32),
    pub fps_milli: u32,
    pub duration_ms: u64,
    pub loop_playback: bool,
    pub started_at: Instant,
}

impl PlayRequest {
    /// A play of this takeover, or `None` for a picture.
    pub(crate) fn for_screen(
        screen: &StreamScreen,
        ffmpeg_path: &str,
        canvas: (u32, u32),
        started_at: Instant,
    ) -> Option<Self> {
        let video = screen.video.as_ref()?;
        Some(Self {
            screen_id: screen.id.clone(),
            file_path: video.file_path.clone(),
            ffmpeg_path: ffmpeg_path.to_string(),
            source_size: (video.width, video.height),
            canvas,
            fps_milli: video
                .fps_milli
                .clamp(1_000, crate::video_takeover::MAX_FPS_MILLI),
            duration_ms: video.duration_ms,
            loop_playback: video.loop_playback,
            started_at,
        })
    }
}

/// The FFmpeg decoding the pass now, so a stop can kill it even while the
/// play thread is blocked reading its pipe (review fix).
#[derive(Default)]
struct DecoderSlot {
    child: StdMutex<Option<Child>>,
}

impl DecoderSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Kills the decoder (its own PID, never a pattern); the play thread
    /// reaps it.
    fn kill(&self) {
        if let Some(child) = self.lock().as_mut() {
            let _ = child.kill();
        }
    }

    /// Takes, kills and reaps the decoder; its error output.
    fn reap(&self) -> String {
        match self.lock().take() {
            Some(child) => reap(child),
            None => String::new(),
        }
    }
}

struct Running {
    screen_id: String,
    generation: u64,
    stop: Arc<AtomicBool>,
    decoder: Arc<DecoderSlot>,
    /// The decoder failed: the still holds until the video's length, but
    /// this play's sound must never start (review fix).
    failed: bool,
}

impl Running {
    fn halt(self) -> String {
        self.stop.store(true, Ordering::Release);
        self.decoder.kill();
        self.screen_id
    }
}

/// The one video takeover playing (one takeover at a time).
#[derive(Default)]
pub(crate) struct VideoTakeoverPlayer {
    frames: Arc<TakeoverFrames>,
    running: StdMutex<Option<Running>>,
}

impl Drop for VideoTakeoverPlayer {
    /// Review fix: a player that goes away (shutdown, a test) leaves no
    /// decoder behind.
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl VideoTakeoverPlayer {
    /// A player whose frames land in the compositor's takeover slot.
    pub(crate) fn with_frames(frames: Arc<TakeoverFrames>) -> Self {
        Self {
            frames,
            running: StdMutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn frames(&self) -> Arc<TakeoverFrames> {
        self.frames.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The takeover playing, if any, and its play's generation.
    pub(crate) fn playing(&self) -> Option<(String, u64)> {
        self.lock()
            .as_ref()
            .map(|running| (running.screen_id.clone(), running.generation))
    }

    /// Whether play `generation` is on and its sound may still start: false
    /// once it stopped, was replaced, or failed.
    pub(crate) fn sound_may_start(&self, generation: u64) -> bool {
        self.lock()
            .as_ref()
            .is_some_and(|running| running.generation == generation && !running.failed)
    }

    /// Marks play `generation` failed (its takeover stays on air until the
    /// video's length). False when it is no longer the play on air.
    pub(crate) fn mark_failed(&self, generation: u64) -> bool {
        match self.lock().as_mut() {
            Some(running) if running.generation == generation => {
                running.failed = true;
                true
            }
            _ => false,
        }
    }

    /// Starts a play (stopping any other). Returns its generation.
    pub(crate) fn start(&self, request: PlayRequest, sink: PlayerSink) -> u64 {
        let mut running = self.lock();
        if let Some(previous) = running.take() {
            previous.halt();
        }
        let generation = self.frames.begin();
        let stop = Arc::new(AtomicBool::new(false));
        let decoder = Arc::new(DecoderSlot::default());
        *running = Some(Running {
            screen_id: request.screen_id.clone(),
            generation,
            stop: stop.clone(),
            decoder: decoder.clone(),
            failed: false,
        });
        drop(running);
        let frames = self.frames.clone();
        let spawned = std::thread::Builder::new()
            .name("video-takeover".to_string())
            .spawn(move || play(request, generation, frames, stop, decoder, sink));
        if let Err(error) = spawned {
            tracing::warn!("Could not start the video takeover thread: {error}");
        }
        generation
    }

    /// Stops whatever plays. The still shows from the next tick.
    pub(crate) fn stop(&self) -> Option<String> {
        let running = self.lock().take();
        self.frames.end();
        running.map(Running::halt)
    }

    /// Stops the play only if it is still `generation` (an end or failure
    /// report racing a newer play changes nothing).
    pub(crate) fn finish(&self, generation: u64) -> bool {
        let mut running = self.lock();
        if running
            .as_ref()
            .is_none_or(|running| running.generation != generation)
        {
            return false;
        }
        if let Some(running) = running.take() {
            running.halt();
        }
        drop(running);
        self.frames.end();
        true
    }
}

/// Whether a pass first asks for hardware decode: VideoToolbox on macOS,
/// with a software retry when it refuses the file (review fix).
const HARDWARE_DECODE_FIRST: bool = cfg!(target_os = "macos");

/// The FFmpeg that decodes one pass.
fn decoder_command(request: &PlayRequest, size: (u32, u32), hardware: bool) -> Command {
    let mut command = Command::new(&request.ffmpeg_path);
    command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    if hardware {
        command.args(["-hwaccel", "videotoolbox"]);
    }
    command
        .arg("-i")
        .arg(crate::ffmpeg::ffmpeg_path_arg(Path::new(
            &request.file_path,
        )))
        .args(["-an", "-sn", "-dn"])
        .arg("-vf")
        .arg(format!(
            "scale={}:{}:flags=bilinear,format=bgra",
            size.0, size.1
        ))
        .arg("-r")
        .arg(format!("{}/1000", request.fps_milli))
        .args(["-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn reap(mut child: Child) -> String {
    let _ = child.kill();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let _ = child.wait();
    stderr.trim().to_string()
}

/// Sleeps until `due`, waking every 5 ms to honour a stop. False when
/// stopped.
fn wait_until(due: Instant, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if now >= due {
            return true;
        }
        std::thread::sleep((due - now).min(Duration::from_millis(5)));
    }
}

/// How a pass ended.
enum Pass {
    /// Every frame was read; this many were in the file.
    Finished(u64),
    Stopped,
    Failed(String),
}

fn play(
    request: PlayRequest,
    generation: u64,
    frames: Arc<TakeoverFrames>,
    stop: Arc<AtomicBool>,
    decoder: Arc<DecoderSlot>,
    sink: PlayerSink,
) {
    let size = fit_size(request.source_size, request.canvas);
    let frame_bytes = size.0 as usize * size.1 as usize * 4;
    let mut pass_started = request.started_at;
    let mut hardware = HARDWARE_DECODE_FIRST;
    let mut announce = true;
    let mut scratch = Vec::new();
    loop {
        if announce {
            sink(PlayerEvent::PassStarted {
                generation,
                at: pass_started,
            });
        }
        let pass = play_pass(
            &request,
            PassContext {
                generation,
                size,
                frame_bytes,
                started: pass_started,
                hardware,
            },
            &frames,
            &stop,
            &decoder,
            &mut scratch,
            &sink,
        );
        match pass {
            Pass::Stopped => return,
            // Hardware decode refused the file before a frame: the same pass
            // again in software, on the same clock.
            Pass::Failed(reason) if hardware => {
                tracing::info!(
                    "VideoToolbox did not decode a video takeover, retrying in software: {reason}"
                );
                hardware = false;
                announce = false;
                continue;
            }
            Pass::Failed(reason) => {
                sink(PlayerEvent::Failed {
                    generation,
                    screen_id: request.screen_id.clone(),
                    reason,
                });
                return;
            }
            Pass::Finished(count) => {
                // The last frame stays up for its own interval.
                let end = pass_started + frame_time(count, request.fps_milli);
                if !wait_until(end, &stop) {
                    return;
                }
                if request.loop_playback && count > 0 {
                    pass_started = end;
                    announce = true;
                    continue;
                }
                sink(PlayerEvent::Ended {
                    generation,
                    screen_id: request.screen_id.clone(),
                });
                return;
            }
        }
    }
}

/// One pass's fixed facts.
struct PassContext {
    generation: u64,
    size: (u32, u32),
    frame_bytes: usize,
    started: Instant,
    hardware: bool,
}

fn play_pass(
    request: &PlayRequest,
    pass: PassContext,
    frames: &TakeoverFrames,
    stop: &AtomicBool,
    decoder: &DecoderSlot,
    scratch: &mut Vec<u8>,
    sink: &PlayerSink,
) -> Pass {
    let PassContext {
        generation,
        size,
        frame_bytes,
        started,
        hardware,
    } = pass;
    let mut child = match decoder_command(request, size, hardware).spawn() {
        Ok(child) => child,
        Err(error) => return Pass::Failed(format!("FFmpeg did not start: {error}")),
    };
    let Some(mut stdout) = child.stdout.take() else {
        reap(child);
        return Pass::Failed("FFmpeg gave no picture pipe.".to_string());
    };
    *decoder.lock() = Some(child);
    let interval = frame_time(1, request.fps_milli);
    let mut index: u64 = 0;
    let mut last_position = Instant::now() - Duration::from_secs(1);
    loop {
        if stop.load(Ordering::Acquire) {
            drop(stdout);
            decoder.reap();
            return Pass::Stopped;
        }
        // One buffer, reused for late frames and recycled from the slot.
        if scratch.len() != frame_bytes {
            *scratch = vec![0u8; frame_bytes];
        }
        if let Err(error) = stdout.read_exact(scratch) {
            drop(stdout);
            let stderr = decoder.reap();
            if stop.load(Ordering::Acquire) {
                return Pass::Stopped;
            }
            if index == 0 {
                return Pass::Failed(if stderr.is_empty() {
                    format!("FFmpeg gave no frame: {error}")
                } else {
                    stderr
                });
            }
            return Pass::Finished(index);
        }
        let due = started + frame_time(index, request.fps_milli);
        index += 1;
        let now = Instant::now();
        if now > due + interval * 2 {
            // Late: drop it, never play behind.
            continue;
        }
        if !wait_until(due, stop) {
            drop(stdout);
            decoder.reap();
            return Pass::Stopped;
        }
        let frame = std::mem::take(scratch);
        match frames.publish_recycling(generation, &request.screen_id, frame, size.0, size.1) {
            Some(recycled) => *scratch = recycled.unwrap_or_default(),
            None => {
                drop(stdout);
                decoder.reap();
                return Pass::Stopped;
            }
        }
        if last_position.elapsed() >= Duration::from_millis(250) {
            last_position = Instant::now();
            let position_ms = (frame_time(index - 1, request.fps_milli).as_millis() as u64)
                .min(request.duration_ms);
            sink(PlayerEvent::Position(ScreenPlayback {
                screen_id: request.screen_id.clone(),
                position_ms,
                duration_ms: request.duration_ms,
                playing: true,
                loop_playback: request.loop_playback,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_due_on_the_constant_rate_grid() {
        assert_eq!(frame_due(Duration::ZERO, 30_000), 0);
        assert_eq!(frame_due(Duration::from_millis(33), 30_000), 0);
        assert_eq!(frame_due(Duration::from_millis(34), 30_000), 1);
        assert_eq!(frame_due(Duration::from_secs(2), 30_000), 60);
        assert_eq!(frame_due(Duration::from_secs(1), 29_970), 29);
        assert_eq!(frame_time(60, 30_000), Duration::from_secs(2));
        assert_eq!(frame_time(0, 60_000), Duration::ZERO);
        // Round trip: a frame's own time is due as that frame.
        for index in [0, 1, 29, 30, 899, 18_000] {
            assert_eq!(frame_due(frame_time(index, 29_970), 29_970), index);
        }
    }

    #[test]
    fn the_decode_size_fits_the_canvas_and_never_enlarges() {
        assert_eq!(fit_size((3840, 2160), (1920, 1080)), (1920, 1080));
        assert_eq!(fit_size((1280, 720), (1920, 1080)), (1280, 720));
        assert_eq!(fit_size((1080, 1920), (1920, 1080)), (608, 1080));
        assert_eq!(fit_size((321, 181), (1920, 1080)), (320, 180));
        assert_eq!(fit_size((1920, 1080), (1080, 1920)), (1080, 608));
    }

    #[test]
    fn a_stopped_plays_late_frame_never_lands() {
        let frames = TakeoverFrames::default();
        let first = frames.begin();
        assert!(frames.publish(first, "intro", vec![1; 16], 2, 2));
        let shown = frames.latest_for("intro").expect("a frame");
        assert!(shown.revision >= FRAME_REVISION_BASE);
        assert!(frames.latest_for("other").is_none());
        let second = frames.begin();
        assert!(
            frames.latest_for("intro").is_none(),
            "a new play starts empty"
        );
        assert!(!frames.publish(first, "intro", vec![2; 16], 2, 2));
        assert!(frames.latest_for("intro").is_none());
        assert!(frames.publish(second, "intro", vec![3; 16], 2, 2));
        let next = frames.latest_for("intro").unwrap();
        assert!(
            next.revision > shown.revision,
            "every frame has a new revision"
        );
        frames.end();
        assert!(frames.latest_for("intro").is_none());
        assert!(!frames.publish(second, "intro", vec![4; 16], 2, 2));
    }

    #[test]
    fn finish_only_ends_its_own_play() {
        let player = VideoTakeoverPlayer::default();
        let sink: PlayerSink = Arc::new(|_| {});
        let request = |id: &str| PlayRequest {
            screen_id: id.to_string(),
            file_path: "/nonexistent/video.mp4".to_string(),
            ffmpeg_path: "/nonexistent/ffmpeg".to_string(),
            source_size: (320, 180),
            canvas: (1920, 1080),
            fps_milli: 30_000,
            duration_ms: 1_000,
            loop_playback: false,
            started_at: Instant::now(),
        };
        let first = player.start(request("a"), sink.clone());
        let second = player.start(request("b"), sink);
        assert!(!player.finish(first), "an old play's end changes nothing");
        assert_eq!(player.playing(), Some(("b".to_string(), second)));
        assert!(player.finish(second));
        assert_eq!(player.playing(), None);
    }

    /// Plays a real 1 s lavfi video to its end through the bundled FFmpeg:
    /// frames land, each with a new revision, and the play reports its end.
    #[test]
    fn a_short_video_plays_to_its_end() {
        let ffmpeg = crate::ffmpeg::resolve_ffmpeg_path(None);
        if Command::new(&ffmpeg).arg("-version").output().is_err() {
            eprintln!("skipping: no FFmpeg at {ffmpeg}");
            return;
        }
        let dir = crate::test_temp_dir::TestTempDir::new("video-takeover-play");
        let file = dir.join("one-second.mov");
        let made = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc2=size=160x90:rate=30:duration=1")
            .args(["-c:v", "mjpeg", "-q:v", "5"])
            .arg(&file)
            .status()
            .expect("run ffmpeg");
        assert!(made.success());

        let player = VideoTakeoverPlayer::default();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let recorded = events.clone();
        let sink: PlayerSink = Arc::new(move |event| recorded.lock().unwrap().push(event));
        let frames = player.frames();
        let generation = player.start(
            PlayRequest {
                screen_id: "clip".to_string(),
                file_path: file.display().to_string(),
                ffmpeg_path: ffmpeg.clone(),
                source_size: (160, 90),
                canvas: (1920, 1080),
                fps_milli: 30_000,
                duration_ms: 1_000,
                loop_playback: false,
                started_at: Instant::now(),
            },
            sink,
        );
        let mut revisions = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(frame) = frames.latest_for("clip") {
                assert_eq!((frame.width, frame.height), (160, 90));
                assert_eq!(frame.bgra.len(), 160 * 90 * 4);
                if revisions.last() != Some(&frame.revision) {
                    revisions.push(frame.revision);
                }
            }
            let ended = events
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, PlayerEvent::Ended { .. }));
            if ended {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let events = events.lock().unwrap().clone();
        assert!(
            events.contains(&PlayerEvent::Ended {
                generation,
                screen_id: "clip".to_string()
            }),
            "the play ends: {events:?}"
        );
        assert!(
            matches!(events.first(), Some(PlayerEvent::PassStarted { generation: g, .. }) if *g == generation)
        );
        assert!(revisions.len() >= 10, "frames moved: {}", revisions.len());
        assert!(revisions.windows(2).all(|pair| pair[1] > pair[0]));
    }

    /// A stand-in FFmpeg: a shell script in a fresh folder.
    #[cfg(unix)]
    fn stand_in_ffmpeg(dir: &crate::test_temp_dir::TestTempDir, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("ffmpeg");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    #[cfg(unix)]
    fn alive(pid: &str) -> bool {
        Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// A decoder that hangs without a frame, then a stop (or a drop): its
    /// own PID is killed and reaped within moments.
    #[cfg(unix)]
    fn a_hung_decoder_dies_when(end: impl FnOnce(VideoTakeoverPlayer)) {
        let dir = crate::test_temp_dir::TestTempDir::new("video-takeover-hung");
        let pid_file = dir.join("pid");
        let ffmpeg = stand_in_ffmpeg(
            &dir,
            &format!("echo $$ > '{}'\nexec sleep 600", pid_file.display()),
        );
        let player = VideoTakeoverPlayer::default();
        player.start(
            PlayRequest {
                screen_id: "hung".to_string(),
                file_path: "/nonexistent/video.mp4".to_string(),
                ffmpeg_path: ffmpeg,
                source_size: (160, 90),
                canvas: (1920, 1080),
                fps_milli: 30_000,
                duration_ms: 1_000,
                loop_playback: false,
                started_at: Instant::now(),
            },
            Arc::new(|_| {}),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file)
                && !pid.trim().is_empty()
            {
                break pid.trim().to_string();
            }
            assert!(Instant::now() < deadline, "the stand-in never started");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(alive(&pid));
        end(player);
        let deadline = Instant::now() + Duration::from_secs(3);
        while alive(&pid) {
            assert!(
                Instant::now() < deadline,
                "the decoder {pid} outlived its stop"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Review fix: stop() kills a decoder blocked before its first frame.
    #[cfg(unix)]
    #[test]
    fn stop_kills_a_decoder_blocked_on_its_pipe() {
        a_hung_decoder_dies_when(|player| {
            assert_eq!(player.stop().as_deref(), Some("hung"));
            // Keep the player alive: only the stop may end the decoder.
            std::thread::sleep(Duration::from_millis(200));
            std::mem::forget(player);
        });
    }

    /// Review fix: a player dropped while playing leaves no decoder behind.
    #[cfg(unix)]
    #[test]
    fn dropping_the_player_kills_its_decoder() {
        a_hung_decoder_dies_when(drop);
    }

    /// Review fix: when VideoToolbox refuses the file the same pass plays in
    /// software. The stand-in refuses `-hwaccel`, then runs the real FFmpeg.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_refused_hardware_decode_plays_in_software() {
        let real = crate::ffmpeg::resolve_ffmpeg_path(None);
        if Command::new(&real).arg("-version").output().is_err() {
            eprintln!("skipping: no FFmpeg at {real}");
            return;
        }
        let dir = crate::test_temp_dir::TestTempDir::new("video-takeover-vt");
        let file = dir.join("half-second.mov");
        assert!(
            Command::new(&real)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i"
                ])
                .arg("testsrc2=size=160x90:rate=30:duration=0.5")
                .args(["-c:v", "mjpeg"])
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        let ffmpeg = stand_in_ffmpeg(
            &dir,
            &format!("case \"$*\" in *hwaccel*) exit 1;; esac\nexec '{real}' \"$@\""),
        );
        let player = VideoTakeoverPlayer::default();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let recorded = events.clone();
        let generation = player.start(
            PlayRequest {
                screen_id: "vt".to_string(),
                file_path: file.display().to_string(),
                ffmpeg_path: ffmpeg,
                source_size: (160, 90),
                canvas: (1920, 1080),
                fps_milli: 30_000,
                duration_ms: 500,
                loop_playback: false,
                started_at: Instant::now(),
            },
            Arc::new(move |event| recorded.lock().unwrap().push(event)),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = events.lock().unwrap().clone();
            if seen
                .iter()
                .any(|event| matches!(event, PlayerEvent::Ended { .. }))
            {
                assert!(
                    !seen
                        .iter()
                        .any(|event| matches!(event, PlayerEvent::Failed { .. })),
                    "{seen:?}"
                );
                let passes = seen
                    .iter()
                    .filter(|event| matches!(event, PlayerEvent::PassStarted { generation: g, .. } if *g == generation))
                    .count();
                assert_eq!(passes, 1, "the retry is the same pass, announced once");
                break;
            }
            assert!(Instant::now() < deadline, "no end: {seen:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Review fix: a published frame's buffer comes back to be read into
    /// once nothing else holds the frame it replaced.
    #[test]
    fn a_replaced_frames_buffer_is_recycled() {
        let frames = TakeoverFrames::default();
        let generation = frames.begin();
        assert_eq!(
            frames.publish_recycling(generation, "a", vec![1; 16], 2, 2),
            Some(None)
        );
        let recycled = frames
            .publish_recycling(generation, "a", vec![2; 16], 2, 2)
            .expect("lands");
        assert_eq!(recycled, Some(vec![1; 16]));
        // A frame the compositor still holds is never handed back.
        let held = frames.latest_for("a").unwrap();
        assert_eq!(
            frames.publish_recycling(generation, "a", vec![3; 16], 2, 2),
            Some(None)
        );
        drop(held);
        frames.end();
        assert_eq!(
            frames.publish_recycling(generation, "a", vec![4; 16], 2, 2),
            None
        );
    }
}

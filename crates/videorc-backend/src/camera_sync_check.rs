//! Plan 279 M8: the Sync check. The creator claps three times where every camera
//! sees it; the microphone says when, and each camera's picture says how much
//! later it shows it.
//!
//! It runs only while nothing records or streams and no room is open, on a
//! microphone of its own that closes with it: the caption tap hears nothing
//! then, and hears a session's sound late. Sound and pictures are read here and
//! dropped; only the delays leave.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use videorc_protocol::cameras::{
    CameraSyncCheckParams, CameraSyncCheckStatus, CameraSyncFailure, CameraSyncMiss,
    CameraSyncPhase, CameraSyncResult, PoolCameraState, SYNC_CHECK_BUSY_CODE,
    SYNC_CHECK_TOO_FEW_CAMERAS_CODE,
};

use crate::audio::AudioFrame;
use crate::camera_clap::{CLAPS, ClapEar, LATEST, Motion, NoDelay};
use crate::preview_camera::camera_frames::{CameraFrameReader, CameraFrameStage};
use crate::state::AppState;

/// How long it waits for the three claps.
const LISTEN_FOR: Duration = Duration::from_secs(20);
/// How long the microphone may take to close behind whoever had it last.
const MICROPHONE_FREE_WITHIN: Duration = Duration::from_secs(10);
/// How soon it notices that a session or a room wants the microphone.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// The pictures are read this small.
const PICTURE_SIDE: u32 = 160;
/// Faster than any camera: every frame counts.
const EVERY_FRAME_HZ: f64 = 240.0;

/// The check that runs, or the last one.
#[derive(Debug, Default)]
pub struct SyncCheck {
    status: CameraSyncCheckStatus,
    /// Set to end the running check.
    cancelled: Arc<AtomicBool>,
}

impl SyncCheck {
    /// The next check, unless one runs that nobody has cancelled. A cancelled
    /// one is over, however long it still takes to end.
    fn begin(&mut self) -> bool {
        if self.status.phase.is_running() && !self.cancelled.load(Ordering::Acquire) {
            return false;
        }
        self.cancelled = Arc::default();
        self.status = CameraSyncCheckStatus {
            check: self.status.check + 1,
            phase: CameraSyncPhase::Listening,
            ..CameraSyncCheckStatus::default()
        };
        true
    }
}

fn lock(check: &StdMutex<SyncCheck>) -> MutexGuard<'_, SyncCheck> {
    check
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn status(state: &AppState) -> CameraSyncCheckStatus {
    lock(&state.camera_sync_check).status.clone()
}

/// `cameras.syncCheck.start`: admits the check and answers at once. A check
/// that already runs is answered as it is; one that was cancelled is over, and
/// the new one waits for its microphone.
pub async fn start(
    state: &AppState,
    params: CameraSyncCheckParams,
) -> Result<CameraSyncCheckStatus, (&'static str, String)> {
    if microphone_is_wanted(state) {
        return Err((
            SYNC_CHECK_BUSY_CODE,
            "The Sync check can't run while you're recording, live or in a room.".to_string(),
        ));
    }
    let cameras: Vec<String> = crate::camera_pool::cameras_status(state)
        .await
        .cameras
        .into_iter()
        .filter(|camera| camera.ready && camera.state == PoolCameraState::Running)
        .map(|camera| camera.camera_id)
        .collect();
    if cameras.len() < 2 {
        return Err((
            SYNC_CHECK_TOO_FEW_CAMERAS_CODE,
            "At least two cameras need a picture.".to_string(),
        ));
    }
    let (status, run) = {
        let mut check = lock(&state.camera_sync_check);
        if !check.begin() {
            return Ok(check.status.clone());
        }
        let run = Run {
            state: state.clone(),
            check: check.status.check,
            cancelled: Arc::clone(&check.cancelled),
        };
        (check.status.clone(), run)
    };
    state.emit_event("cameras.syncCheck.changed", status.clone());
    let runtime = state.clone();
    runtime.spawn_process_task(async move {
        let outcome = run.measure(cameras, params.microphone_id).await;
        run.finish(outcome);
    });
    Ok(status)
}

/// `cameras.syncCheck.cancel`: ends the running check with nothing measured.
pub fn cancel(state: &AppState) -> CameraSyncCheckStatus {
    let check = lock(&state.camera_sync_check);
    check.cancelled.store(true, Ordering::Release);
    check.status.clone()
}

/// A session or a talk-show room has, or is about to get, the microphone.
/// Clips alone count as a session from their start to their end: the app stops
/// them before it asks for a check.
fn microphone_is_wanted(state: &AppState) -> bool {
    let work = state.ffmpeg_work.snapshot();
    work.capture_active
        || work.capture_waiting > 0
        || !state.capture_interruption.capture_admission_is_idle()
        || crate::cloud_show::lock(&state.cloud_show)
            .talk_show_room_show_id()
            .is_some()
}

struct Run {
    state: AppState,
    check: u64,
    cancelled: Arc<AtomicBool>,
}

impl Run {
    /// Changes the status, unless a later check has taken its place.
    fn update(&self, change: impl FnOnce(&mut CameraSyncCheckStatus)) {
        let status = {
            let mut check = lock(&self.state.camera_sync_check);
            if check.status.check != self.check {
                return;
            }
            change(&mut check.status);
            check.status.clone()
        };
        self.state.emit_event("cameras.syncCheck.changed", status);
    }

    fn finish(&self, outcome: Result<Vec<CameraSyncResult>, CameraSyncFailure>) {
        self.update(|status| match outcome {
            Ok(cameras) => {
                status.phase = CameraSyncPhase::Done;
                status.cameras = cameras;
            }
            Err(failure) => {
                status.phase = CameraSyncPhase::Failed;
                status.failure = Some(failure);
            }
        });
    }

    /// Why the check has to end now, if it has to.
    fn stopped(&self) -> Option<CameraSyncFailure> {
        if self.cancelled.load(Ordering::Acquire) {
            return Some(CameraSyncFailure::Cancelled);
        }
        microphone_is_wanted(&self.state).then_some(CameraSyncFailure::SessionStarted)
    }

    async fn measure(
        &self,
        cameras: Vec<String>,
        microphone_id: String,
    ) -> Result<Vec<CameraSyncResult>, CameraSyncFailure> {
        let (microphone, frames) = self.open_microphone(&microphone_id).await?;
        let watched: Vec<_> = cameras
            .into_iter()
            .map(|camera_id| Watched::open(&self.state, camera_id))
            .collect();
        let claps = self.listen(frames).await?;
        drop(microphone);
        self.update(|status| status.phase = CameraSyncPhase::Measuring);
        // The slowest camera it can find shows the last clap only now.
        let last = claps[claps.len() - 1];
        while last.elapsed() < LATEST + LOOK_EVERY * 2 {
            if let Some(failure) = self.stopped() {
                return Err(failure);
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        results(watched.iter().map(|camera| camera.result(&claps)).collect())
    }

    /// The three claps, as the microphone hears them.
    async fn listen(
        &self,
        frames: std::sync::mpsc::Receiver<AudioFrame>,
    ) -> Result<Vec<Instant>, CameraSyncFailure> {
        let (heard, mut hears) = mpsc::unbounded_channel();
        let ended = Arc::new(AtomicBool::new(false));
        let _end = EndOnDrop(Arc::clone(&ended));
        tokio::task::spawn_blocking(move || hear_claps(&frames, &heard, &ended));
        let deadline = Instant::now() + LISTEN_FOR;
        let mut claps = Vec::with_capacity(CLAPS);
        while claps.len() < CLAPS {
            if let Some(failure) = self.stopped() {
                return Err(failure);
            }
            if Instant::now() >= deadline {
                return Err(CameraSyncFailure::TooFewClaps);
            }
            match tokio::time::timeout(LOOK_EVERY, hears.recv()).await {
                Ok(Some(clap)) => {
                    claps.push(clap);
                    self.update(|status| status.claps = claps.len() as u32);
                }
                Ok(None) => return Err(CameraSyncFailure::Microphone { detail: None }),
                Err(_) => {}
            }
        }
        Ok(claps)
    }

    /// The check before this one, once cancelled, still has to let go of it.
    async fn claim_microphone(&self) -> Result<crate::room_microphone::Claim, CameraSyncFailure> {
        let deadline = Instant::now() + MICROPHONE_FREE_WITHIN;
        loop {
            if let Some(failure) = self.stopped() {
                return Err(failure);
            }
            if let Some(claim) = crate::room_microphone::claim() {
                return Ok(claim);
            }
            if Instant::now() >= deadline {
                return Err(CameraSyncFailure::Microphone { detail: None });
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }

    /// A microphone of the check's own. It is the only one open: the standby
    /// one is closed first, and can't open again before this one has closed.
    async fn open_microphone(
        &self,
        microphone_id: &str,
    ) -> Result<(OwnMicrophone, std::sync::mpsc::Receiver<AudioFrame>), CameraSyncFailure> {
        let failed = |detail: String| CameraSyncFailure::Microphone {
            detail: Some(detail),
        };
        let claim = self.claim_microphone().await?;
        self.state.warm_microphone.disarm();
        if !self.state.warm_microphone.wait_for_open().await {
            return Err(failed("The standby microphone is still opening.".into()));
        }
        // Whoever had it last, a session that just ended too, has closed it.
        let closed =
            tokio::task::spawn_blocking(crate::session_audio::room_microphone_cleanup_ready).await;
        if !closed.unwrap_or(false) {
            return Err(failed("The last microphone is still closing.".into()));
        }
        if let Some(failure) = self.stopped() {
            return Err(failure);
        }
        let source = if let Some(id) = crate::audio::parse_coreaudio_microphone_id(microphone_id) {
            crate::session_audio::prepare_initial_native(id).await
        } else {
            let ffmpeg = crate::ffmpeg::resolve_ffmpeg_path(None);
            crate::session_audio::prepare_initial_adapter(microphone_id.to_string(), ffmpeg).await
        };
        let mut source = source.map_err(|error| failed(error.to_string()))?;
        let frames = source
            .take_frames()
            .ok_or_else(|| failed("The microphone gave no sound.".into()))?;
        let microphone = OwnMicrophone {
            _source: source,
            _claim: claim,
        };
        Ok((microphone, frames))
    }
}

/// Closed before the claim on it goes back.
struct OwnMicrophone {
    _source: crate::session_audio::InitialAudioSource,
    _claim: crate::room_microphone::Claim,
}

struct EndOnDrop(Arc<AtomicBool>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Sends the time of every clap in the microphone's frames until `ended`, the
/// frames stop or nobody listens.
fn hear_claps(
    frames: &std::sync::mpsc::Receiver<AudioFrame>,
    heard: &mpsc::UnboundedSender<Instant>,
    ended: &AtomicBool,
) {
    let mut ear: Option<(u32, ClapEar)> = None;
    while !ended.load(Ordering::Acquire) {
        let frame = match frames.recv_timeout(LOOK_EVERY) {
            Ok(frame) => frame,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let channels = usize::from(frame.channels.max(1));
        let mono: Vec<f32> = frame
            .samples
            .chunks_exact(channels)
            .map(|sample| sample.iter().sum::<f32>() / channels as f32)
            .collect();
        if mono.is_empty() || frame.sample_rate == 0 {
            continue;
        }
        // A frame carries the time of its end.
        let lasts = Duration::from_secs_f64(mono.len() as f64 / f64::from(frame.sample_rate));
        let from = frame.captured_at.checked_sub(lasts);
        let from = from.unwrap_or(frame.captured_at);
        if ear
            .as_ref()
            .is_none_or(|(rate, _)| *rate != frame.sample_rate)
        {
            ear = Some((frame.sample_rate, ClapEar::new(frame.sample_rate)));
        }
        let Some((_, ear)) = ear.as_mut() else {
            continue;
        };
        for clap in ear.listen(&mono, from) {
            if heard.send(clap).is_err() {
                return;
            }
        }
    }
}

/// One camera, read until this is dropped.
struct Watched {
    camera_id: String,
    motion: Arc<StdMutex<Motion>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Watched {
    fn open(state: &AppState, camera_id: String) -> Self {
        let motion = Arc::new(StdMutex::new(Motion::default()));
        let camera = state.cameras.entry_showing(Some(&camera_id));
        let seen = Arc::clone(&motion);
        let reader = tokio::spawn(async move {
            let Some(mut frames) = CameraFrameReader::published(camera, EVERY_FRAME_HZ).await
            else {
                return;
            };
            while let Some(frame) = frames.next().await {
                // The cover hides the hands; between it and a picture there is
                // no motion to read.
                if frame.stage() == CameraFrameStage::Cover {
                    continue;
                }
                let arrived = frame.arrived_at();
                let grey = tokio::task::spawn_blocking(move || frame.luma(PICTURE_SIDE)).await;
                let Ok(Some(grey)) = grey else {
                    continue;
                };
                seen.lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .see(arrived, &grey.values);
            }
        });
        Self {
            camera_id,
            motion,
            reader,
        }
    }

    fn result(&self, claps: &[Instant]) -> CameraSyncResult {
        let motion = self
            .motion
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let delay = motion.delay(claps);
        CameraSyncResult {
            camera_id: self.camera_id.clone(),
            delay_ms: delay.ok(),
            miss: delay.err().map(|miss| match miss {
                NoDelay::Unseen => CameraSyncMiss::Unseen,
                NoDelay::Unclear => CameraSyncMiss::Unclear,
            }),
        }
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// One measured camera is enough: the microphone can be moved to match it.
fn results(cameras: Vec<CameraSyncResult>) -> Result<Vec<CameraSyncResult>, CameraSyncFailure> {
    let missed = |miss| cameras.iter().all(|camera| camera.miss == Some(miss));
    if missed(CameraSyncMiss::Unseen) {
        return Err(CameraSyncFailure::Unseen);
    }
    if cameras.iter().all(|camera| camera.delay_ms.is_none()) {
        return Err(CameraSyncFailure::Unclear);
    }
    Ok(cameras)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(number: u8, delay_ms: Option<i32>, miss: Option<CameraSyncMiss>) -> CameraSyncResult {
        CameraSyncResult {
            camera_id: format!("camera:{number}"),
            delay_ms,
            miss,
        }
    }

    #[test]
    fn a_camera_that_missed_the_claps_does_not_spoil_the_others() {
        let unseen = Some(CameraSyncMiss::Unseen);
        let unclear = Some(CameraSyncMiss::Unclear);
        let one = vec![result(1, Some(40), None), result(2, None, unseen)];
        assert_eq!(results(one.clone()), Ok(one));
        assert_eq!(
            results(vec![result(1, None, unseen), result(2, None, unseen)]),
            Err(CameraSyncFailure::Unseen)
        );
        assert_eq!(
            results(vec![result(1, None, unseen), result(2, None, unclear)]),
            Err(CameraSyncFailure::Unclear)
        );
    }

    /// The claps are timed by the microphone's own clock: the time a frame was
    /// captured, whenever it is read, with no playout delay in it.
    #[test]
    fn a_clap_is_timed_by_when_the_microphone_heard_it() {
        const RATE: u32 = 48_000;
        const PACKET: Duration = Duration::from_millis(20);
        let start = Instant::now();
        let clap_after = [500.0_f64, 1_450.0, 2_300.0];
        let (sender, frames) = std::sync::mpsc::channel();
        for packet in 0..150_u32 {
            let from = PACKET * packet;
            let samples = (0..RATE / 50)
                .flat_map(|index| {
                    let at = from.as_secs_f64() * 1_000.0 + f64::from(index) / 48.0;
                    let clap: f64 = clap_after
                        .iter()
                        .filter(|clap| at >= **clap)
                        .map(|clap| (-(at - clap) / 6.0).exp())
                        .sum();
                    let edge = if index % 2 == 0 { 0.5 } else { -0.5 };
                    // Heard on one side only, as from a mono microphone.
                    [(clap * edge) as f32, 0.0]
                })
                .collect();
            let frame = AudioFrame {
                timestamp_micros: 0,
                captured_within: None,
                captured_at: start + from + PACKET,
                sample_rate: RATE,
                channels: 2,
                samples,
            };
            sender.send(frame).unwrap();
        }
        drop(sender);
        let (heard, mut hears) = mpsc::unbounded_channel();
        hear_claps(&frames, &heard, &AtomicBool::new(false));
        for clap in clap_after {
            let at = hears.try_recv().unwrap() - start;
            assert!((at.as_secs_f64() * 1_000.0 - clap).abs() < 2.0, "{at:?}");
        }
        assert!(hears.try_recv().is_err());
    }

    /// Close and Start again, faster than the first check can end.
    #[test]
    fn a_new_check_never_takes_over_a_cancelled_one() {
        let mut check = SyncCheck::default();
        assert!(check.begin());
        assert!(!check.begin(), "the one that runs is answered");
        let first = Arc::clone(&check.cancelled);
        first.store(true, Ordering::Release);
        assert!(check.begin());
        assert_eq!(check.status.check, 2);
        assert!(!check.cancelled.load(Ordering::Acquire));
        assert!(first.load(Ordering::Acquire), "the first one still ends");
    }

    #[tokio::test]
    async fn a_check_needs_two_cameras_and_a_free_microphone() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = AppState::new(
            "sync-check-test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let params = CameraSyncCheckParams {
            microphone_id: "microphone:coreaudio:1".to_string(),
        };
        let refused = start(&state, params.clone()).await.unwrap_err();
        assert_eq!(refused.0, SYNC_CHECK_TOO_FEW_CAMERAS_CODE);
        let permit = state.ffmpeg_work.begin_capture_when_available().await;
        let refused = start(&state, params.clone()).await.unwrap_err();
        assert_eq!(refused.0, SYNC_CHECK_BUSY_CODE);
        drop(permit);
        // Clips alone: a light capture, whose session holds the admission.
        let clips = state.capture_interruption.try_begin_session_start();
        clips.unwrap().commit();
        let refused = start(&state, params.clone()).await.unwrap_err();
        assert_eq!(refused.0, SYNC_CHECK_BUSY_CODE);
        state.capture_interruption.capture_finished();
        let refused = start(&state, params).await.unwrap_err();
        assert_eq!(refused.0, SYNC_CHECK_TOO_FEW_CAMERAS_CODE);
        assert_eq!(status(&state), CameraSyncCheckStatus::default());
    }
}

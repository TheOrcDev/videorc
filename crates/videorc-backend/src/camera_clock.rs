//! Plan 279 M8: the pool's one clock. [`crate::camera_sync`] has the rules; this
//! keeps each camera's delay, tells its store how far to hold it back, and
//! fixes all of it for a session, whose microphone can't move while it runs.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use videorc_protocol::cameras::ReadyCamera;

use super::{CameraPool, PoolState};
use crate::camera_sync::{CameraTiming, CommonClock};
use crate::protocol::AudioSettings;
use crate::state::AppState;

#[derive(Debug, Default)]
pub(super) struct PoolClock {
    /// By the id the ready list gave the camera.
    timings: BTreeMap<String, CameraTiming>,
    session: Weak<SessionClock>,
}

/// The clock a session runs on, for as long as it holds this. A new delay or
/// trim counts from the next one.
#[derive(Debug)]
pub(crate) struct SessionClock {
    common: Option<CommonClock>,
    timings: BTreeMap<String, CameraTiming>,
}

impl SessionClock {
    /// The microphone goes as late as the cameras. That takes the place of the
    /// streamer's own Microphone sync, which would count the delay twice.
    pub(crate) fn move_microphone(&self, audio: &mut AudioSettings) {
        if let Some(common) = self.common {
            audio.microphone_sync_offset_ms = common.delay_ms;
        }
    }
}

impl PoolState {
    pub(super) fn note_timings(&mut self, cameras: &[ReadyCamera]) {
        self.clock.timings = cameras
            .iter()
            .map(|camera| {
                let timing = CameraTiming {
                    measured_ms: camera.delay_ms,
                    trim_ms: camera.trim_ms,
                };
                (camera.camera_id.clone(), timing)
            })
            .collect();
    }

    fn common_clock(&self) -> Option<CommonClock> {
        let ready: Vec<_> = self.clock.timings.values().copied().collect();
        CommonClock::of(&ready)
    }

    fn timing_in(
        &self,
        timings: &BTreeMap<String, CameraTiming>,
        camera_id: &str,
    ) -> Option<CameraTiming> {
        timings.get(camera_id).copied().or_else(|| {
            timings
                .iter()
                .find(|(id, _)| self.same_camera(id, camera_id))
                .map(|(_, timing)| *timing)
        })
    }

    /// The clock that runs now and a camera's place on it; `None` without one.
    fn clock_and_timing(&self, camera_id: &str) -> Option<(CommonClock, Option<CameraTiming>)> {
        let session = self.clock.session.upgrade();
        let common = match session.as_ref() {
            Some(session) => session.common,
            None => self.common_clock(),
        }?;
        let timing = session
            .as_ref()
            .and_then(|session| self.timing_in(&session.timings, camera_id))
            .or_else(|| self.timing_in(&self.clock.timings, camera_id));
        Some((common, timing))
    }

    /// How far a camera is held back; `None` without a common clock. One outside
    /// the ready list is shown as it comes.
    pub(super) fn hold_for(&self, camera_id: &str) -> Option<Duration> {
        let (common, timing) = self.clock_and_timing(camera_id)?;
        Some(timing.map_or(Duration::ZERO, |timing| common.hold(timing)))
    }

    /// It is too far behind to be lined up with the others.
    pub(super) fn is_too_slow(&self, camera_id: &str) -> bool {
        match self.clock_and_timing(camera_id) {
            Some((common, timing)) => timing.is_some_and(|timing| common.is_too_late(timing)),
            None => self
                .timing_in(&self.clock.timings, camera_id)
                .is_some_and(CameraTiming::is_too_slow),
        }
    }
}

impl CameraPool {
    pub(crate) fn hold_for(&self, camera_id: &str) -> Option<Duration> {
        self.lock().hold_for(camera_id)
    }

    /// Every open camera held back as the ready list, or the running session,
    /// asks for.
    pub(super) async fn hold_cameras(&self, state: &AppState) {
        for camera in self.entries() {
            crate::preview_camera::hold_camera(state, &camera).await;
        }
    }

    /// Fixes the clock for the session that keeps the answer.
    pub(crate) async fn start_session_clock(&self, state: &AppState) -> Arc<SessionClock> {
        let session = {
            let mut pool = self.lock();
            let session = Arc::new(SessionClock {
                common: pool.common_clock(),
                timings: pool.clock.timings.clone(),
            });
            pool.clock.session = Arc::downgrade(&session);
            session
        };
        self.hold_cameras(state).await;
        session
    }
}

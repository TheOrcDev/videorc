//! The performance check nobody asked for: first-run setup starts it as it
//! opens, but someone who leaves setup before the engine has answered never
//! got one, nor did anyone on Linux, where setup does not open by itself.
//! The engine says when a check is owed (`performance.check.get`'s `owed`:
//! none ever ran to its end here); this picks the quiet moment for it.

use std::time::{Duration, Instant};

use videorc_protocol::PerformanceCheckOwed;

use super::{Inner, Studio, StudioBackend};

/// After setup closed or the app started: the Preview and the Clips ring
/// come up first.
const SETTLE: Duration = Duration::from_secs(5);
/// After a take, or a check that made way for one: someone who records again
/// at once meets no check.
const REST: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hindrance {
    /// Setup is open, or the Studio is not up yet.
    Opening,
    /// The streamer uses the Studio for something a check would disturb.
    InUse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwedCheckStep {
    /// None is owed: there is nothing left to look for.
    Settled,
    /// Look again when the Studio changes.
    Blocked,
    /// Look again after this long, or when the Studio changes.
    Wait(Duration),
    /// Now ([`Studio::run_owed_performance_check`]).
    Start,
}

/// Where the wait for a quiet moment stands.
#[derive(Debug, Clone, Copy)]
pub(super) struct OwedCheck {
    hindrance: Option<Hindrance>,
    not_before: Option<Instant>,
}

impl Default for OwedCheck {
    fn default() -> Self {
        Self {
            hindrance: Some(Hindrance::Opening),
            not_before: None,
        }
    }
}

impl OwedCheck {
    fn step(&mut self, hindrance: Option<Hindrance>, now: Instant) -> OwedCheckStep {
        if hindrance.is_some() {
            self.hindrance = self.hindrance.max(hindrance);
            return OwedCheckStep::Blocked;
        }
        if let Some(over) = self.hindrance.take() {
            let pause = match over {
                Hindrance::Opening => SETTLE,
                Hindrance::InUse => REST,
            };
            self.not_before = self.not_before.max(Some(now + pause));
        }
        match self.not_before {
            Some(at) if at > now => OwedCheckStep::Wait(at - now),
            _ => OwedCheckStep::Start,
        }
    }

    /// Not now: whatever this one meets, the next comes no sooner.
    fn rest(&mut self, now: Instant) {
        self.not_before = Some(now + REST);
    }
}

impl Inner {
    /// A take, a talk-show room, a Sync check or the scene editor. Clips
    /// alone is none of them.
    pub(super) fn streamer_uses_the_studio(&self) -> bool {
        let session = &self.session;
        (session.phase().is_active() && !session.status().replay_only)
            || session.start_pending()
            || session.stop_pending()
            || self.clips.holds_the_studio()
            || self.scene_edit_mode
    }

    fn owed_check_hindrance(&self, setup_open: bool) -> Option<Hindrance> {
        if self.streamer_uses_the_studio() {
            return Some(Hindrance::InUse);
        }
        (setup_open || !self.bootstrapped || self.performance.hold).then_some(Hindrance::Opening)
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Whether an owed check may start at `now`. `setup_open`: setup shows,
    /// or it is not decided yet whether it will.
    pub fn owed_performance_check(&self, setup_open: bool, now: Instant) -> OwedCheckStep {
        let mut guard = self.lock();
        let inner = &mut *guard;
        let hindrance = inner.owed_check_hindrance(setup_open);
        let owed = match inner.performance.state.as_ref() {
            Some(state) if !state.running => state.owed.is_some(),
            _ => {
                // Not answered yet, or one runs.
                inner.owed_check.step(hindrance, now);
                return OwedCheckStep::Blocked;
            }
        };
        let step = inner.owed_check.step(hindrance, now);
        if owed || inner.performance.hold {
            step
        } else {
            OwedCheckStep::Settled
        }
    }

    /// Asks the engine again, for what only it sees (an export, a finishing
    /// file, a busy computer), then runs the check. True when it started.
    pub async fn run_owed_performance_check(
        &self,
        params: videorc_protocol::PerformanceCheckRunParams,
    ) -> bool {
        let generation = {
            let mut inner = self.lock();
            inner.owed_check.rest(Instant::now());
            inner.bootstrap_generation
        };
        self.read_performance_check(generation).await;
        {
            let inner = self.lock();
            let now = inner
                .performance
                .state
                .as_ref()
                .is_some_and(|state| state.owed == Some(PerformanceCheckOwed::Now));
            // Setup may have been opened again meanwhile: the check may run
            // behind it, as it does on a first run.
            if !now || inner.owed_check_hindrance(false).is_some() {
                return false;
            }
        }
        self.start_performance_check(params, true).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::studio::test_support::Silent;

    fn answered(studio: &Studio<Silent>, state: serde_json::Value) {
        studio.lock().performance.state = Some(serde_json::from_value(state).expect("state"));
    }

    fn studio() -> Studio<Silent> {
        let studio = Studio::new(
            std::sync::Arc::new(Silent),
            crate::studio::StudioConfig::default(),
        );
        studio.lock().bootstrapped = true;
        studio
    }

    fn owed() -> serde_json::Value {
        json!({ "running": false, "stale": false, "owed": "now" })
    }

    /// Setup skipped at once: the engine's answer comes later, and the check
    /// then runs by itself.
    #[test]
    fn a_setup_left_before_the_answer_still_gets_its_check() {
        let studio = studio();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!(
            studio.owed_performance_check(true, start),
            OwedCheckStep::Blocked
        );
        assert_eq!(
            studio.owed_performance_check(false, at(100)),
            OwedCheckStep::Blocked,
            "no answer yet"
        );
        answered(&studio, owed());
        assert_eq!(
            studio.owed_performance_check(false, at(4_100)),
            OwedCheckStep::Wait(Duration::from_secs(1))
        );
        assert_eq!(
            studio.owed_performance_check(false, at(5_100)),
            OwedCheckStep::Start
        );
    }

    /// Record wins, and the check comes back a minute after the take, however
    /// long that ran without the Studio changing.
    #[test]
    fn a_take_puts_the_check_off() {
        let studio = studio();
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        answered(&studio, owed());
        studio.owed_performance_check(false, start);
        let status = |state: &str| {
            serde_json::from_value(json!({
                "state": state,
                "outputPath": null,
                "startedAt": null,
                "pid": null,
                "message": null,
            }))
            .expect("status")
        };
        studio
            .lock()
            .session
            .set_status_for_test(status("recording"));
        assert_eq!(
            studio.owed_performance_check(false, at(10)),
            OwedCheckStep::Blocked
        );
        studio.lock().session.set_status_for_test(status("idle"));
        assert_eq!(
            studio.owed_performance_check(false, at(3_600)),
            OwedCheckStep::Wait(REST)
        );
        assert_eq!(
            studio.owed_performance_check(false, at(3_660)),
            OwedCheckStep::Start
        );
    }

    /// Clips alone is no take; an open scene editor waits.
    #[test]
    fn what_the_streamer_uses_is_not_disturbed() {
        let studio = studio();
        let start = Instant::now();
        answered(&studio, owed());
        studio.owed_performance_check(false, start);
        let later = start + SETTLE;
        assert_eq!(
            studio.owed_performance_check(false, later),
            OwedCheckStep::Start
        );
        studio.lock().scene_edit_mode = true;
        assert_eq!(
            studio.owed_performance_check(false, later),
            OwedCheckStep::Blocked
        );
        studio.lock().scene_edit_mode = false;
        assert_eq!(
            studio.owed_performance_check(false, later),
            OwedCheckStep::Wait(REST)
        );
    }

    /// One that ran to its end is never repeated, and one that runs is not
    /// started twice.
    #[test]
    fn a_finished_check_settles_it() {
        let studio = studio();
        let now = Instant::now();
        answered(&studio, json!({ "running": true, "stale": false }));
        assert_eq!(
            studio.owed_performance_check(false, now),
            OwedCheckStep::Blocked
        );
        answered(&studio, json!({ "running": false, "stale": false }));
        assert_eq!(
            studio.owed_performance_check(false, now),
            OwedCheckStep::Settled
        );
    }

    /// The engine refuses or does not answer: the next try is a minute away,
    /// not at once.
    #[tokio::test]
    async fn a_try_that_came_to_nothing_rests() {
        let studio = studio();
        answered(&studio, owed());
        let params = videorc_protocol::PerformanceCheckRunParams {
            ceiling_width: 1920,
            ceiling_height: 1080,
            ceiling_fps: 30,
            separate_source_recordings: false,
        };
        studio.run_owed_performance_check(params).await;
        assert!(!studio.lock().performance.hold, "nothing is left held");
        assert!(matches!(
            studio.owed_performance_check(false, Instant::now()),
            OwedCheckStep::Wait(_)
        ));
    }
}

//! The compositor-side plumbing every renderer shares (plan 190).
//!
//! - [`LiveBackgroundRuntime`] lives in `CompositorRuntime`: one phase clock
//!   per compositor run, synced to the scene's `background.live` once per
//!   tick (a single `Option` check while no live background shows).
//! - [`LiveBackgroundFrameInput`] is what a leg draws this tick, cloned into
//!   the render cache: the spec, the resolved look, the clock and Dim.
//! - [`LiveBackgroundBoard`] is where a renderer reports how it draws (shader,
//!   half, still and why) and what it holds (programs, scratch bytes); the
//!   compositor status publishes it.

use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use super::clock::LiveBackgroundClock;
use super::looks::LiveLook;
use super::room::{RoomFilms, RoomFrame, room_name};
use crate::protocol::{EffectiveSceneBackground, LiveBackgroundSpec, LiveBackgroundStatus};

/// The compositor tick a frame input is drawn on: the publish instant every
/// leg of the tick shares (so every leg reads the same phase), the loop's
/// frame interval and whether this tick missed its deadline (the loop's own
/// late-tick signal: a tick gap that skipped an interval, or a previous
/// publish that ran past the interval). The guard reads the last two, and
/// `takeover`: whether a takeover screen stands in for the scene this tick.
#[derive(Debug, Clone, Copy)]
pub struct LiveBackgroundTick {
    pub at: Instant,
    pub frame_interval: Duration,
    pub missed_deadline: bool,
    /// A takeover screen is drawn in place of the scene's sources this tick.
    /// The guard takes no reading on such a tick (`guard.rs`).
    pub takeover: bool,
}

impl LiveBackgroundTick {
    pub fn new(at: Instant, frame_interval: Duration, missed_deadline: bool) -> Self {
        Self {
            at,
            frame_interval,
            missed_deadline,
            takeover: false,
        }
    }

    /// The same tick with a takeover screen up (`true`) or not.
    pub fn under_takeover(self, takeover: bool) -> Self {
        Self { takeover, ..self }
    }

    /// A tick whose deadline nobody measured (tests, the cache refresh before
    /// the publish stamps the real one): 60 fps, on time.
    pub fn unmeasured(at: Instant) -> Self {
        Self::new(at, Duration::from_nanos(16_666_667), false)
    }
}

#[derive(Debug, Clone)]
pub struct LiveBackgroundRuntime {
    spec: LiveBackgroundSpec,
    clock: LiveBackgroundClock,
    /// A room's films, while the scene shows a room.
    room: Option<Arc<RoomFilms>>,
}

/// Follow the scene's live spec: start, re-base (look or motion) or stop.
pub fn sync(
    slot: &mut Option<LiveBackgroundRuntime>,
    spec: Option<&LiveBackgroundSpec>,
    now: Instant,
) {
    match (slot.as_mut(), spec) {
        (Some(runtime), None) => {
            tracing::info!(
                "live background {:?} stopped: the scene has none",
                runtime.spec.id
            );
            *slot = None;
        }
        (None, None) => {}
        (None, Some(spec)) => {
            tracing::info!("live background {:?} ({}) started", spec.id, spec.look);
            *slot = Some(LiveBackgroundRuntime {
                spec: spec.clone(),
                clock: LiveBackgroundClock::start(spec, now),
                room: None,
            })
        }
        (Some(runtime), Some(spec)) => {
            if runtime.spec != *spec {
                runtime.clock.update(spec, now);
                if runtime.spec.id != spec.id {
                    runtime.room = None;
                }
                runtime.spec = spec.clone();
            }
        }
    }
}

impl LiveBackgroundRuntime {
    /// Start the room's films when the background is one and they don't play
    /// yet. Every other background: one compare.
    pub fn follow_room(&mut self, background: &EffectiveSceneBackground) {
        if self.room.is_some() {
            return;
        }
        if let Some(name) = room_name(self.spec.id) {
            self.room = Some(Arc::new(RoomFilms::start(
                name,
                background.managed_asset_path.clone().into(),
                crate::ffmpeg::resolve_ffmpeg_path(None),
            )));
        }
    }

    /// This tick's input for the background the runtime follows. `board` is
    /// where the leg's renderer reports; `tick` is re-stamped by the publish
    /// with the tick's real instant and deadline.
    pub fn frame_input(
        &self,
        background: &EffectiveSceneBackground,
        board: &Arc<LiveBackgroundBoard>,
        tick: LiveBackgroundTick,
    ) -> LiveBackgroundFrameInput {
        let (look, requested_look) = super::resolve(&self.spec);
        LiveBackgroundFrameInput {
            spec: self.spec.clone(),
            look,
            requested_look,
            clock: self.clock.clone(),
            room: self.room.clone(),
            dim: (background.dim_percent / 100.0).clamp(0.0, 0.8) as f32,
            board: Arc::clone(board),
            tick,
        }
    }
}

/// The room's pictures aren't read yet, or can't be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomNotReady;

/// What a leg draws this tick.
#[derive(Debug, Clone)]
pub struct LiveBackgroundFrameInput {
    pub spec: LiveBackgroundSpec,
    pub look: &'static LiveLook,
    /// The spec's look when this build doesn't know it (status only).
    pub requested_look: Option<String>,
    clock: LiveBackgroundClock,
    room: Option<Arc<RoomFilms>>,
    /// Dim as 0–0.8.
    pub dim: f32,
    /// Where the leg's renderer reports how it draws and what it holds.
    pub board: Arc<LiveBackgroundBoard>,
    /// The tick this input is drawn on (`phase_at(tick.at)` is its phase).
    pub tick: LiveBackgroundTick,
}

impl LiveBackgroundFrameInput {
    /// The phase at a frame's publish instant; every leg of a tick passes the
    /// same instant, so every leg draws the same frame.
    pub fn phase_at(&self, at: Instant) -> f64 {
        self.clock.phase_at(at)
    }

    /// What a room draws this tick. `Ok(None)` for every other background;
    /// `Err` while the room's files are read: the poster, without a reason.
    pub fn room_frame(&self) -> Result<Option<RoomFrame>, RoomNotReady> {
        if room_name(self.spec.id).is_none() {
            return Ok(None);
        }
        let films = self.room.as_ref().ok_or(RoomNotReady)?;
        films.frame_at(self.tick.at).map(Some).ok_or(RoomNotReady)
    }

    /// A status with this input's identity.
    pub fn status(
        &self,
        rendering: crate::protocol::LiveBackgroundRendering,
        reason: Option<crate::protocol::LiveBackgroundStillReason>,
        p95_ms: Option<f64>,
    ) -> LiveBackgroundStatus {
        LiveBackgroundStatus {
            id: self.spec.id,
            look: self.look.id.to_string(),
            rendering,
            reason,
            p95_ms,
            requested_look: self.requested_look.clone(),
        }
    }
}

/// Plan 190 D7: the start notice when the legacy FFmpeg graph (4K60, bridge
/// off) records a live background as its poster.
pub const LEGACY_GRAPH_NOTICE: &str =
    "Live backgrounds move up to 4K30. This session shows yours as a still frame.";

/// The health event when the budget guard falls back to the poster.
pub const GPU_BUDGET_NOTICE: &str =
    "Your graphics card is busy, so the live background is showing a still frame.";

/// Whether a status change is an entry into the guard's poster: say it once
/// per entry, not on every status refresh. The guard climbs back by itself
/// (`guard.rs`), so a later fall is a new entry and is said again; its
/// doubling wait keeps that to six an hour at most.
pub fn entered_gpu_budget_still(
    previous: Option<&LiveBackgroundStatus>,
    next: Option<&LiveBackgroundStatus>,
) -> bool {
    let budget = |status: Option<&LiveBackgroundStatus>| {
        status.is_some_and(|status| {
            status.reason == Some(crate::protocol::LiveBackgroundStillReason::GpuBudget)
        })
    };
    budget(next) && !budget(previous)
}

/// A finished live frame for the CPU compositor (plan 190 S5): top-down BGRA
/// at the background's internal size, drawn up like a picture. The Linux GLES
/// renderer produces it; the compositor wraps it as an image source.
#[derive(Debug, Clone)]
pub struct CpuLiveFrame {
    pub bgra: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Increments per frame; the CPU path's content revision.
    pub sequence: u64,
    /// How the renderer drew it (the Linux renderer reports it).
    #[cfg_attr(
        not(any(target_os = "linux", feature = "live-background-gl-check")),
        allow(dead_code)
    )]
    pub rendering: crate::protocol::LiveBackgroundRendering,
}

#[derive(Debug, Default, Clone)]
struct BoardState {
    status: Option<LiveBackgroundStatus>,
    /// Counts the status reports (never reset), so a renderer withdraws
    /// only the status it put up last.
    reports: u64,
    programs: u32,
    scratch_bytes: u64,
}

/// Renderers report here; `try_update_compositor_status` publishes it.
#[derive(Debug, Default)]
pub struct LiveBackgroundBoard {
    state: StdMutex<BoardState>,
}

impl LiveBackgroundBoard {
    /// Put up a status; the returned ticket withdraws it (`withdraw`).
    pub fn report(&self, status: LiveBackgroundStatus) -> u64 {
        let mut state = self.lock();
        state.status = Some(status);
        state.reports += 1;
        state.reports
    }

    /// Report only when the status differs from the one on the board (the
    /// CPU fallbacks call this every frame).
    #[cfg(not(target_os = "linux"))]
    pub fn report_if_changed(&self, status: LiveBackgroundStatus) {
        let mut state = self.lock();
        if state.status.as_ref() != Some(&status) {
            state.status = Some(status);
            state.reports += 1;
        }
    }

    /// Take down the status `ticket` put up, unless a later report replaced
    /// it (a new run's renderer may already report while the old one stops).
    #[cfg_attr(
        not(any(test, target_os = "linux", feature = "live-background-gl-check")),
        allow(dead_code)
    )]
    pub fn withdraw(&self, ticket: u64) {
        let mut state = self.lock();
        if state.reports == ticket {
            state.status = None;
        }
    }

    /// The programs built and scratch bytes held by the live background
    /// renderers of this run (both 0 while no live background shows).
    pub fn set_resources(&self, programs: u32, scratch_bytes: u64) {
        let mut state = self.lock();
        state.programs = programs;
        state.scratch_bytes = scratch_bytes;
    }

    pub fn clear(&self) {
        let mut state = self.lock();
        *state = BoardState {
            reports: state.reports,
            ..BoardState::default()
        };
    }

    pub fn snapshot(&self) -> (Option<LiveBackgroundStatus>, u32, u64) {
        let state = self.lock();
        (state.status.clone(), state.programs, state.scratch_bytes)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BoardState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::protocol::{
        LiveBackgroundId, LiveBackgroundMotion, LiveBackgroundRendering, LiveBackgroundStillReason,
    };

    fn spec(look: &str) -> LiveBackgroundSpec {
        LiveBackgroundSpec {
            id: LiveBackgroundId::Silk,
            look: look.to_string(),
            motion: LiveBackgroundMotion::Calm,
        }
    }

    #[test]
    fn sync_starts_rebases_and_stops() {
        let now = Instant::now();
        let mut slot = None;
        sync(&mut slot, None, now);
        assert!(slot.is_none());
        sync(&mut slot, Some(&spec("satin")), now);
        let started = slot.clone().unwrap();
        assert_eq!(started.clock.phase_at(now), 3.0);
        let later = now + Duration::from_secs(4);
        let before = started.clock.phase_at(later);
        sync(&mut slot, Some(&spec("midnight")), later);
        assert!((slot.as_ref().unwrap().clock.phase_at(later) - before).abs() < 1e-9);
        sync(&mut slot, None, later);
        assert!(slot.is_none());
    }

    /// From one room straight to the other: the first room's films end, and
    /// the second gets its own. A new motion or look keeps the films.
    #[test]
    fn another_room_gets_its_own_films() {
        let now = Instant::now();
        let room = |id, motion| LiveBackgroundSpec {
            id,
            look: "daylight".to_string(),
            motion,
        };
        let background = EffectiveSceneBackground {
            asset_id: "live-none".to_string(),
            managed_asset_path: "no-such-folder/live-none.webp".to_string(),
            fit: crate::protocol::BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 0.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: None,
        };
        let mut slot = None;
        let mut films_of = |id, motion| {
            sync(&mut slot, Some(&room(id, motion)), now);
            let runtime = slot.as_mut().unwrap();
            runtime.follow_room(&background);
            runtime.room.clone().unwrap()
        };
        let villa = films_of(LiveBackgroundId::SeaVilla, LiveBackgroundMotion::Calm);
        let same = films_of(LiveBackgroundId::SeaVilla, LiveBackgroundMotion::Normal);
        assert!(Arc::ptr_eq(&villa, &same));
        let robots = films_of(LiveBackgroundId::RobotRoom, LiveBackgroundMotion::Normal);
        assert!(!Arc::ptr_eq(&villa, &robots));
        drop(same);
        assert_eq!(Arc::strong_count(&villa), 1, "nobody plays the villa on");
    }

    #[test]
    fn frame_input_resolves_unknown_looks_and_dim() {
        let now = Instant::now();
        let mut slot = None;
        sync(&mut slot, Some(&spec("lava")), now);
        let background = EffectiveSceneBackground {
            asset_id: "live-silk-satin".to_string(),
            managed_asset_path: "live-silk-satin.webp".to_string(),
            fit: crate::protocol::BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 95.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: Some(spec("lava")),
        };
        let input = slot.unwrap().frame_input(
            &background,
            &Arc::default(),
            LiveBackgroundTick::unmeasured(now),
        );
        assert_eq!(input.look.id, "satin");
        assert_eq!(input.requested_look.as_deref(), Some("lava"));
        assert_eq!(input.dim, 0.8);
        let status = input.status(
            LiveBackgroundRendering::Still,
            Some(LiveBackgroundStillReason::Forced),
            None,
        );
        assert_eq!(status.look, "satin");
        assert_eq!(status.requested_look.as_deref(), Some("lava"));
    }

    #[test]
    fn the_budget_notice_fires_once_on_entering_the_poster() {
        let input = {
            let mut slot = None;
            sync(&mut slot, Some(&spec("satin")), Instant::now());
            slot.unwrap()
        };
        let background = EffectiveSceneBackground {
            asset_id: "live-silk-satin".to_string(),
            managed_asset_path: "live-silk-satin.webp".to_string(),
            fit: crate::protocol::BackgroundFit::Fill,
            scale: 100.0,
            offset_x: 0.0,
            offset_y: 0.0,
            blur_px: 0.0,
            dim_percent: 0.0,
            saturation_percent: 100.0,
            vignette_percent: 0.0,
            visibility_percent: 20.0,
            live: Some(spec("satin")),
        };
        let input = input.frame_input(
            &background,
            &Arc::default(),
            LiveBackgroundTick::unmeasured(Instant::now()),
        );
        let half = input.status(LiveBackgroundRendering::Half, None, Some(4.0));
        let still = input.status(
            LiveBackgroundRendering::Still,
            Some(LiveBackgroundStillReason::GpuBudget),
            Some(5.0),
        );
        let forced = input.status(
            LiveBackgroundRendering::Still,
            Some(LiveBackgroundStillReason::Forced),
            None,
        );
        assert!(entered_gpu_budget_still(Some(&half), Some(&still)));
        assert!(entered_gpu_budget_still(None, Some(&still)));
        assert!(!entered_gpu_budget_still(Some(&still), Some(&still)));
        assert!(!entered_gpu_budget_still(Some(&half), Some(&forced)));
        assert!(!entered_gpu_budget_still(Some(&still), None));
    }

    #[test]
    fn the_board_starts_empty_and_clears() {
        let board = LiveBackgroundBoard::default();
        assert_eq!(board.snapshot(), (None, 0, 0));
        board.set_resources(2, 1024);
        assert_eq!(board.snapshot().1, 2);
        board.clear();
        assert_eq!(board.snapshot(), (None, 0, 0));
    }

    #[test]
    fn a_withdraw_takes_down_only_the_status_its_ticket_put_up() {
        let board = LiveBackgroundBoard::default();
        let status = |rendering| LiveBackgroundStatus {
            id: LiveBackgroundId::Silk,
            look: "satin".to_string(),
            rendering,
            reason: None,
            p95_ms: None,
            requested_look: None,
        };
        let rendering = |board: &LiveBackgroundBoard| board.snapshot().0.map(|s| s.rendering);
        // A clear never lets an old ticket take down a later report.
        let before_clear = board.report(status(LiveBackgroundRendering::Shader));
        board.clear();
        board.report(status(LiveBackgroundRendering::Half));
        board.withdraw(before_clear);
        assert_eq!(rendering(&board), Some(LiveBackgroundRendering::Half));
        // A stopping run's renderer leaves a newer run's report up...
        let old = board.report(status(LiveBackgroundRendering::Shader));
        let new = board.report(status(LiveBackgroundRendering::Shader));
        board.withdraw(old);
        assert_eq!(rendering(&board), Some(LiveBackgroundRendering::Shader));
        // ...and takes down its own.
        board.set_resources(1, 64);
        board.withdraw(new);
        assert_eq!(board.snapshot(), (None, 1, 64));
    }
}

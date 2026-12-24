//! Bounded, leased snapshots for the three local outputs of an ISO take.
//! Compositor publication never waits for readers. Readers latch a completed
//! compositor tick by CFR index; a slow reader cannot pin unbounded history.
//!
//! Plan 200 D1: Combined is never the output that fails. When any member
//! falls too far behind, the Screen and Camera members shed first (each ends
//! at its own last latched tick) and Combined continues alone. One pause of an
//! encoder is not that: the late member catches up (W135).
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{CompositorFrameExportHandle, CompositorPixelFormat};
use crate::frame_store::FrameHandle;

type Handle = FrameHandle<CompositorPixelFormat, CompositorFrameExportHandle>;
pub(crate) const COMBINED: usize = 0;
pub(crate) const SCREEN: usize = 1;
pub(crate) const CAMERA: usize = 2;
const MEMBERS: usize = 3;
const INDEXED_BATCHES: u64 = 2;
/// W135: how far one member may trail the others before the separate files
/// shed. Two ticks once: a single pause of one encoder, 100 ms at 30 fps or
/// 50 ms at 60 fps, ended both files for the rest of the take. The same 250 ms
/// as the writers' own lag limit (`ISO_SHED_LAG`).
const LATE_LIMIT_MS: u64 = 250;
/// The encoders come up one after another, so a separate file may be this late
/// in the first `START_MS` of a take. Combined never gets more than
/// `LATE_LIMIT_MS`: beyond it the other two encoders make way.
const START_LATE_LIMIT_MS: u64 = 1_000;
const START_MS: u64 = 2_000;
/// Stop gives a file 250 ms to encode what it still owes
/// (`ISO_TERMINAL_VIDEO_DRAIN`), and one that misses that fails and is not
/// published. A separate file later than half of that ends at its own last
/// tick instead: a clean, slightly shorter file.
const STOP_LATE_LIMIT_MS: u64 = 125;
/// The separate files, which shed before Combined (plan 200 D1).
const SEPARATE_MEMBERS: [usize; 2] = [SCREEN, CAMERA];
pub(crate) const FELL_BEHIND: &str = "ISO output fell behind the bounded completed-frame history";
pub(crate) const LEFT_BATCH: &str = "ISO output left the completed-frame batch";

/// The content-clock instant a shed role's file ends at: the end of its
/// `frames`-th CFR frame from the take's epoch. Integer nanoseconds, so the
/// writer's terminal check (`ceil(elapsed * fps)`) lands on `frames` exactly.
pub(crate) fn source_iso_frame_boundary(epoch: Instant, fps: u32, frames: u64) -> Instant {
    let nanos = u128::from(frames) * 1_000_000_000 / u128::from(fps.max(1));
    epoch + Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

pub(crate) struct SourceIsoLeasedFrame {
    pub frame: Handle,
    #[cfg(target_os = "macos")]
    _native_lease: Option<crate::metal_compositor::MetalTargetInFlightGuard>,
}

impl std::fmt::Debug for SourceIsoLeasedFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceIsoLeasedFrame")
            .field("sequence", &self.frame.sequence)
            .finish()
    }
}

impl SourceIsoLeasedFrame {
    // Called on the compositor thread before it can compose the next tick.
    fn new(frame: Handle) -> Arc<Self> {
        Arc::new(Self {
            #[cfg(target_os = "macos")]
            _native_lease: frame
                .metadata
                .metal_target_pixel_buffer()
                .map(|target| target.begin_in_flight()),
            frame,
        })
    }
}

#[derive(Clone, Debug)]
struct SourceIsoCompletedBatch {
    generation: u64,
    pub frames: [Option<Arc<SourceIsoLeasedFrame>>; MEMBERS],
}

#[derive(Clone, Copy)]
pub(crate) struct SourceIsoFrameTiming {
    pub captured_at: Instant,
    pub presented_at: Instant,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SourceIsoBatchMembership {
    generation: u64,
    pub active: [bool; MEMBERS],
}

#[derive(Debug)]
struct BatchState {
    membership: SourceIsoBatchMembership,
    latest: Option<SourceIsoCompletedBatch>,
    indexed: VecDeque<(u64, SourceIsoCompletedBatch)>,
    highest_index: Option<u64>,
    /// The highest CFR index each member latched (plan 200 D1).
    last_index: [Option<u64>; MEMBERS],
    /// Frames a shed member's file keeps: its last latched index plus one.
    shed_frames: [Option<u64>; MEMBERS],
    /// The take's one shed notice has been claimed.
    shed_reported: bool,
    /// The member that fell too far behind and by how many ticks, for the log.
    shed_by: Option<(usize, u64)>,
    /// [`SourceIsoBatchStore::shed_late_files_at_stop`] has judged the files.
    judged_at_stop: bool,
    /// Turns the late limits into ticks. Zero: nobody may be late.
    fps: u64,
}

impl BatchState {
    /// Plan 200 D1: retire every still-active separate member at its own last
    /// latched tick and rebase the history on Combined, which continues alone
    /// (or as the only member left). Leases move into `retired` so the caller
    /// drops them outside the lock. False when no separate member was active.
    fn shed_separate_members(&mut self, retired: &mut Vec<Arc<SourceIsoLeasedFrame>>) -> bool {
        let mut shed = false;
        for role in SEPARATE_MEMBERS {
            if self.membership.active[role] {
                self.membership.active[role] = false;
                self.shed_frames[role] = Some(self.last_index[role].map_or(0, |index| index + 1));
                shed = true;
            }
        }
        if !shed {
            return false;
        }
        self.membership.generation += 1;
        let generation = self.membership.generation;
        if let Some(batch) = self.latest.as_mut() {
            for role in SEPARATE_MEMBERS {
                retired.extend(batch.frames[role].take());
            }
            batch.generation = generation;
        }
        // Older latched ticks were fixed for the slowest member; Combined's
        // later indices read the newest completed tick instead of an older
        // latched one, so its content never steps backwards.
        retired.extend(
            self.indexed
                .drain(..)
                .flat_map(|(_, batch)| batch.frames.into_iter().flatten()),
        );
        self.highest_index = self.last_index[COMBINED];
        true
    }

    /// End one member's part in the batch and let go of its pictures.
    fn leave(&mut self, role: usize, retired: &mut Vec<Arc<SourceIsoLeasedFrame>>) {
        self.membership.active[role] = false;
        self.membership.generation += 1;
        let generation = self.membership.generation;
        for batch in self
            .latest
            .iter_mut()
            .chain(self.indexed.iter_mut().map(|(_, batch)| batch))
        {
            retired.extend(batch.frames[role].take());
            batch.generation = generation;
        }
    }

    fn behind(&self, index: u64) -> bool {
        self.highest_index
            .is_some_and(|highest| index < highest.saturating_sub(INDEXED_BATCHES - 1))
    }

    fn late_by(&self, index: u64) -> u64 {
        self.highest_index
            .map_or(0, |highest| highest.saturating_sub(index))
    }

    /// A member behind the history that can still catch up takes the oldest
    /// tick kept: a picture a little newer than the others had for that index,
    /// so no older one stays in memory for it. The oldest tick only moves
    /// forward, so the file's pictures never step back.
    fn late_frame(&self, index: u64, role: usize) -> Option<Arc<SourceIsoLeasedFrame>> {
        let late = self.late_by(index);
        let starting = role != COMBINED && index * 1_000 < START_MS * self.fps;
        let limit_ms = if starting {
            START_LATE_LIMIT_MS
        } else {
            LATE_LIMIT_MS
        };
        if late * 1_000 > limit_ms * self.fps {
            return None;
        }
        self.indexed
            .front()
            .and_then(|(_, batch)| batch.frames[role].clone())
    }
}

#[derive(Debug)]
pub(crate) struct SourceIsoBatchStore {
    state: Mutex<BatchState>,
}

impl Default for SourceIsoBatchStore {
    fn default() -> Self {
        Self {
            state: Mutex::new(BatchState {
                membership: SourceIsoBatchMembership {
                    generation: 0,
                    active: [true; MEMBERS],
                },
                latest: None,
                indexed: VecDeque::new(),
                highest_index: None,
                last_index: [None; MEMBERS],
                shed_frames: [None; MEMBERS],
                shed_reported: false,
                shed_by: None,
                judged_at_stop: false,
                fps: 0,
            }),
        }
    }
}

impl SourceIsoBatchStore {
    /// The take's frame rate, set before its writers start.
    pub fn set_fps(&self, fps: u32) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).fps = u64::from(fps);
    }

    pub fn membership(&self) -> SourceIsoBatchMembership {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .membership
    }

    /// Promote only a completely rendered tick. Held/busy targets never become
    /// fresh evidence. Native pins are acquired outside the shared lock while
    /// the compositor still owns this tick, before any target can be reused.
    pub fn publish(
        &self,
        membership: SourceIsoBatchMembership,
        sequence: u64,
        frames: [Option<Handle>; MEMBERS],
    ) -> bool {
        if !membership.active.iter().any(|active| *active)
            || frames.iter().zip(membership.active).any(|(frame, active)| {
                active
                    && frame
                        .as_ref()
                        .is_none_or(|frame| frame.sequence != sequence)
            })
        {
            return false;
        }
        let candidate = SourceIsoCompletedBatch {
            generation: membership.generation,
            frames: std::array::from_fn(|role| {
                membership.active[role]
                    .then(|| frames[role].clone().map(SourceIsoLeasedFrame::new))
                    .flatten()
            }),
        };
        let retired = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.membership.generation != membership.generation {
                return false;
            }
            state.latest.replace(candidate)
        };
        drop(retired);
        true
    }

    /// The first reader fixes this CFR index for all live local outputs. The
    /// eligibility predicate only sees copied clock metadata, never native
    /// leases. It must be pure, bounded and may not acquire any other lock.
    pub fn select(
        &self,
        index: u64,
        role: usize,
        eligible: impl FnOnce([Option<SourceIsoFrameTiming>; MEMBERS]) -> bool,
    ) -> Result<Option<Arc<SourceIsoLeasedFrame>>, &'static str> {
        let mut retired = Vec::new();
        // Declared before the guard so shed leases drop after it unlocks.
        let mut shed_leases = Vec::new();
        let selected = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.membership.active[role] {
                return Err(LEFT_BATCH);
            }
            if state.behind(index) {
                if let Some(frame) = state.late_frame(index, role) {
                    state.last_index[role] =
                        Some(state.last_index[role].map_or(index, |at| at.max(index)));
                    return Ok(Some(frame));
                }
                // Plan 200 D1: the separate files shed first. A lagging
                // separate member ends here; a lagging Combined continues on
                // the rebased history. Only a Combined with no separate
                // member left to shed reports the lag.
                let late = state.late_by(index);
                if !state.shed_separate_members(&mut shed_leases) {
                    return Err(FELL_BEHIND);
                }
                state.shed_by = Some((role, late));
                if role != COMBINED {
                    return Err(LEFT_BATCH);
                }
            }
            if let Some(selected) = state
                .indexed
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, batch)| batch.frames[role].clone())
            {
                state.last_index[role] =
                    Some(state.last_index[role].map_or(index, |at| at.max(index)));
                return Ok(selected);
            }
            let Some(candidate) = state.latest.as_ref() else {
                return Ok(None);
            };
            let timing = std::array::from_fn(|role| {
                candidate.frames[role]
                    .as_ref()
                    .map(|frame| SourceIsoFrameTiming {
                        captured_at: frame.frame.captured_at,
                        presented_at: frame
                            .frame
                            .metadata
                            .presentation_at()
                            .unwrap_or(frame.frame.captured_at),
                    })
            });
            if !eligible(timing) {
                return Ok(None);
            }
            let candidate = candidate.clone();
            let selected = candidate.frames[role].clone();
            let highest = state
                .highest_index
                .map_or(index, |previous| previous.max(index));
            state.highest_index = Some(highest);
            state.last_index[role] = Some(state.last_index[role].map_or(index, |at| at.max(index)));
            state.indexed.push_back((index, candidate));
            let floor = highest.saturating_sub(INDEXED_BATCHES - 1);
            let mut position = 0;
            while position < state.indexed.len() {
                if state.indexed[position].0 < floor {
                    retired.push(state.indexed.remove(position).unwrap());
                } else {
                    position += 1;
                }
            }
            selected
        };
        drop(retired);
        drop(shed_leases);
        Ok(selected)
    }

    /// Plan 200 D1: an encoder fell behind real time (the bridge's lag
    /// trigger). Shed the separate files so Combined keeps up. True when this
    /// call shed at least one member.
    pub fn shed_separate_files(&self) -> bool {
        let mut retired = Vec::new();
        let shed = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .shed_separate_members(&mut retired);
        drop(retired);
        shed
    }

    /// W135: Stop reached a separate file that is still catching up, further
    /// behind than the Stop drain can encode. It ends at its own last latched
    /// tick; the other files are not touched. Both files are judged at once and
    /// only once: every encoder and supervisor asks, and they act on the same
    /// answer, which the take's one notice names.
    pub fn shed_late_files_at_stop(&self) {
        let mut retired = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if std::mem::replace(&mut state.judged_at_stop, true) {
                return;
            }
            for role in SEPARATE_MEMBERS {
                let Some(last) = state.last_index[role].filter(|_| state.membership.active[role])
                else {
                    continue;
                };
                let late = state.late_by(last);
                if late * 1_000 > STOP_LATE_LIMIT_MS * state.fps {
                    state.shed_frames[role] = Some(last + 1);
                    state.shed_by.get_or_insert((role, late));
                    state.leave(role, &mut retired);
                }
            }
        }
        drop(retired);
    }

    /// Frames a shed member's file keeps, or `None` while it records (or
    /// when it left the batch any other way).
    pub fn shed_frames(&self, role: usize) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .shed_frames[role]
    }

    /// The take's one shed notice: `Some` for exactly one caller after a shed,
    /// with the frames each shed file keeps. A member that never took a frame
    /// is left out: the take had no such file, or its file is empty and says
    /// so itself.
    pub fn claim_shed_report(&self) -> Option<[Option<u64>; MEMBERS]> {
        let (kept, shed_by) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.shed_reported || state.shed_frames.iter().all(Option::is_none) {
                return None;
            }
            state.shed_reported = true;
            let kept = state
                .shed_frames
                .map(|frames| frames.filter(|frames| *frames > 0));
            (kept, state.shed_by)
        };
        // The writers' own lag limit logs itself where it fires.
        if let Some((role, late_frames)) = shed_by {
            tracing::warn!(
                role = ["combined", "screen", "camera"][role],
                late_frames,
                "separate source files shed: one encoder fell too far behind the others"
            );
        }
        Some(kept)
    }

    /// Membership is terminal for this take: re-adding a source does not
    /// resurrect its recording. Return a pre-boundary snapshot for a local
    /// removal tail, then release all coordinator-held leases for this role.
    pub fn retire(
        &self,
        role: usize,
        boundary: Option<Instant>,
    ) -> Option<Arc<SourceIsoLeasedFrame>> {
        let mut retired = Vec::new();
        let eligible = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.membership.active[role] {
                return None;
            }
            let eligible = boundary.and_then(|boundary| {
                state
                    .latest
                    .iter()
                    .chain(state.indexed.iter().map(|(_, batch)| batch))
                    .filter_map(|batch| batch.frames[role].as_ref())
                    .filter(|frame| frame.frame.captured_at <= boundary)
                    .max_by_key(|frame| frame.frame.sequence)
                    .cloned()
            });
            state.leave(role, &mut retired);
            eligible
        };
        drop(retired);
        eligible
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_store::FrameStore;
    use std::time::Duration;

    fn frames(sequence: u64, at: Instant) -> [Option<Handle>; MEMBERS] {
        std::array::from_fn(|role| {
            let mut store = FrameStore::new(1);
            store.publish_with_metadata(
                sequence,
                2,
                2,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                CompositorFrameExportHandle::default().with_presentation_time(at),
                at - Duration::from_millis(role as u64),
                vec![sequence as u8; 6],
            );
            store.latest()
        })
    }

    #[test]
    fn source_iso_completed_batch_latches_a_tick_across_interleaved_publication() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        assert!(store.publish(store.membership(), 145, frames(145, at)));
        let mut partial = frames(146, at + Duration::from_millis(16));
        partial[CAMERA] = frames(145, at)[CAMERA].take();
        assert!(!store.publish(store.membership(), 146, partial));
        let combined = store.select(129, COMBINED, |_| true).unwrap().unwrap();
        assert!(store.publish(
            store.membership(),
            146,
            frames(146, at + Duration::from_millis(16))
        ));
        let camera = store.select(129, CAMERA, |_| true).unwrap().unwrap();
        assert_eq!(combined.frame.sequence, 145);
        assert_eq!(camera.frame.sequence, 145);
        assert_eq!(camera.frame.captured_at, at - Duration::from_millis(2));
        assert_eq!(
            store
                .select(130, SCREEN, |_| true)
                .unwrap()
                .unwrap()
                .frame
                .sequence,
            146
        );
    }

    #[test]
    fn source_iso_completed_batches_bound_history_and_retire_members_permanently() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        for index in 0..4 {
            store.publish(store.membership(), index + 10, frames(index + 10, at));
            store.select(index, COMBINED, |_| true).unwrap();
        }
        // A member that falls behind this history sheds the separate files
        // (plan 200 D1, covered below); here every member keeps up.
        assert_eq!(store.state.lock().unwrap().indexed.len(), 2);
        let stale_membership = store.membership();
        assert!(store.retire(CAMERA, Some(at)).is_some());
        assert!(store.select(3, CAMERA, |_| true).is_err());
        assert!(!store.publish(stale_membership, 14, frames(14, at)));
        let mut remaining = frames(14, at);
        remaining[CAMERA] = None;
        assert!(store.publish(store.membership(), 14, remaining));
        assert_eq!(
            store
                .select(4, SCREEN, |_| true)
                .unwrap()
                .unwrap()
                .frame
                .sequence,
            14
        );
        store.retire(SCREEN, None);
        store.retire(COMBINED, None);
        let state = store.state.lock().unwrap();
        assert!(
            state
                .latest
                .as_ref()
                .unwrap()
                .frames
                .iter()
                .all(Option::is_none)
        );
        assert!(
            state
                .indexed
                .iter()
                .all(|(_, batch)| batch.frames.iter().all(Option::is_none))
        );
    }
    /// Screen and Camera latch indices 0..=3 while Combined stays at 0.
    fn separate_files_ahead_of_combined(store: &SourceIsoBatchStore, at: Instant) {
        for index in 0..4 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            if index == 0 {
                store.select(0, COMBINED, |_| true).unwrap();
            }
            store.select(index, SCREEN, |_| true).unwrap();
            store.select(index, CAMERA, |_| true).unwrap();
        }
    }

    /// Every member latches 0..=`from`, then all but `late` go on to `to`.
    fn one_member_pauses(fps: u32, late: usize, from: u64, to: u64) -> SourceIsoBatchStore {
        let store = SourceIsoBatchStore::default();
        store.set_fps(fps);
        let at = Instant::now();
        for index in 0..=to {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            for role in [COMBINED, SCREEN, CAMERA] {
                if role != late || index <= from {
                    store.select(index, role, |_| true).unwrap();
                }
            }
        }
        store
    }

    #[test]
    fn one_pause_of_any_encoder_is_caught_up_and_ends_no_file() {
        // The pauses that ended both files: 100 ms at 30 fps, 50 ms at 60 fps,
        // up to the 250 ms limit; at the start of a take and well into it.
        for (fps, pauses) in [(30, [3, 7]), (60, [3, 15])] {
            for late in [COMBINED, SCREEN, CAMERA] {
                for (from, pause) in [(0, pauses[0]), (0, pauses[1]), (300, pauses[1])] {
                    let to = from + 1 + pause;
                    let store = one_member_pauses(fps, late, from, to);
                    let mut shown = from + 10;
                    for index in from + 1..=to {
                        let sequence = store
                            .select(index, late, |_| true)
                            .unwrap_or_else(|error| panic!("{fps} fps, member {late}: {error}"))
                            .expect("a late member always has a picture")
                            .frame
                            .sequence;
                        assert!(sequence >= shown, "a picture stepped back");
                        assert!(sequence >= index + 10, "a picture from before its tick");
                        shown = sequence;
                    }
                    assert_eq!(shown, to + 10, "caught up with the others");
                    assert_eq!(store.membership().active, [true; MEMBERS]);
                    assert_eq!(store.shed_frames(SCREEN), None);
                    assert_eq!(store.claim_shed_report(), None);
                    // Nothing extra was kept for it.
                    assert!(store.state.lock().unwrap().indexed.len() <= 2);
                }
            }
        }
    }

    #[test]
    fn a_member_too_far_behind_still_sheds_the_separate_files() {
        let ends = |late: usize, from: u64, ticks: u64| {
            let store = one_member_pauses(30, late, from, from + 1 + ticks);
            let result = store.select(from + 1, late, |_| true);
            assert_eq!(
                result.is_err(),
                late != COMBINED && !store.membership().active[late]
            );
            let state = store.state.lock().unwrap();
            assert_eq!(state.shed_by.is_some(), !state.membership.active[SCREEN]);
            assert!(state.shed_by.is_none_or(|by| by == (late, ticks)));
            !state.membership.active[SCREEN]
        };
        // Combined gets 250 ms, also at the start: it never waits for the others.
        assert!(!ends(COMBINED, 0, 7));
        assert!(ends(COMBINED, 0, 8));
        assert!(ends(COMBINED, 300, 8));
        // A separate file gets 1 s in the first 2 s of a take, 250 ms after.
        for role in [SCREEN, CAMERA] {
            assert!(!ends(role, 0, 30));
            assert!(ends(role, 0, 31));
            assert!(!ends(role, 58, 30));
            assert!(ends(role, 59, 30));
            assert!(!ends(role, 300, 7));
            assert!(ends(role, 300, 8));
        }
    }

    #[test]
    fn stop_ends_a_file_that_is_still_catching_up_at_its_own_last_tick() {
        for (fps, fits) in [(30, 3), (60, 7)] {
            for late in [SCREEN, CAMERA] {
                let other = SCREEN + CAMERA - late;
                // Late, but the Stop drain has time for it: it ends with the take.
                let store = one_member_pauses(fps, late, 5, 5 + fits);
                store.shed_late_files_at_stop();
                assert_eq!(store.shed_frames(late), None);
                assert_eq!(store.membership().active, [true; MEMBERS]);

                // One tick more is too late, up to the whole second a start allows.
                for ticks in [fits + 1, u64::from(fps) - 1] {
                    let store = one_member_pauses(fps, late, 5, 5 + ticks);
                    store.shed_late_files_at_stop();
                    assert_eq!(store.shed_frames(late), Some(6), "what it encoded");
                    assert_eq!(store.shed_frames(other), None, "the other file is whole");
                    let active = store.membership().active;
                    assert!(active[COMBINED] && active[other] && !active[late]);
                    assert_eq!(store.select(6, late, |_| true).unwrap_err(), LEFT_BATCH);
                    // The notice names this file alone.
                    let mut kept = [None; MEMBERS];
                    kept[late] = Some(6);
                    assert_eq!(store.claim_shed_report(), Some(kept));
                }

                // Judged once: an answer already acted on never changes.
                let store = one_member_pauses(fps, late, 5, 5 + fits);
                store.shed_late_files_at_stop();
                let at = Instant::now();
                let next = 6 + fits;
                assert!(store.publish(store.membership(), next + 10, frames(next + 10, at)));
                store.select(next, COMBINED, |_| true).unwrap();
                store.shed_late_files_at_stop();
                assert_eq!(store.shed_frames(late), None);
            }
        }
    }

    #[test]
    fn a_lagging_combined_sheds_the_separate_files_and_keeps_recording() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        separate_files_ahead_of_combined(&store, at);
        assert_eq!(store.claim_shed_report(), None, "nothing shed yet");
        // Index 1 is past the two-tick history the separate files fixed.
        // Before plan 200 this was Combined's terminal error.
        let combined = store
            .select(1, COMBINED, |_| true)
            .expect("Combined never fails while separate files can shed")
            .expect("the newest completed tick");
        assert_eq!(combined.frame.sequence, 13);
        assert_eq!(store.membership().active, [true, false, false]);
        // Each separate file ends at its own last latched tick.
        assert_eq!(store.shed_frames(SCREEN), Some(4));
        assert_eq!(store.shed_frames(CAMERA), Some(4));
        assert_eq!(store.shed_frames(COMBINED), None);
        assert_eq!(store.select(4, SCREEN, |_| true).unwrap_err(), LEFT_BATCH);
        assert_eq!(store.select(4, CAMERA, |_| true).unwrap_err(), LEFT_BATCH);
        // No separate lease outlives the shed.
        {
            let state = store.state.lock().unwrap();
            assert!(state.indexed.iter().all(|(_, batch)| {
                batch.frames[SCREEN].is_none() && batch.frames[CAMERA].is_none()
            }));
            let latest = state.latest.as_ref().unwrap();
            assert!(latest.frames[SCREEN].is_none() && latest.frames[CAMERA].is_none());
        }
        // Combined continues alone on the rebased history.
        let mut alone = frames(14, at);
        alone[SCREEN] = None;
        alone[CAMERA] = None;
        assert!(store.publish(store.membership(), 14, alone));
        for index in 2..6 {
            let frame = store.select(index, COMBINED, |_| true).unwrap().unwrap();
            assert_eq!(frame.frame.sequence, 14);
        }
        // One notice per take, with each file's own end.
        assert_eq!(store.claim_shed_report(), Some([None, Some(4), Some(4)]));
        assert_eq!(store.claim_shed_report(), None);
        assert!(!store.shed_separate_files(), "nothing left to shed");
    }

    #[test]
    fn a_lagging_separate_file_sheds_both_and_combined_never_sees_the_lag() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        for index in 0..4 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            store.select(index, COMBINED, |_| true).unwrap();
            store.select(index, CAMERA, |_| true).unwrap();
            if index == 0 {
                store.select(0, SCREEN, |_| true).unwrap();
            }
        }
        assert_eq!(store.select(1, SCREEN, |_| true).unwrap_err(), LEFT_BATCH);
        assert_eq!(store.shed_frames(SCREEN), Some(1));
        assert_eq!(store.shed_frames(CAMERA), Some(4));
        let mut alone = frames(14, at);
        alone[SCREEN] = None;
        alone[CAMERA] = None;
        assert!(store.publish(store.membership(), 14, alone));
        assert_eq!(
            store
                .select(4, COMBINED, |_| true)
                .unwrap()
                .unwrap()
                .frame
                .sequence,
            14
        );
    }

    #[test]
    fn the_lag_trigger_sheds_once_and_a_retired_member_is_not_shed() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        assert!(store.publish(store.membership(), 10, frames(10, at)));
        for role in [COMBINED, SCREEN, CAMERA] {
            store.select(0, role, |_| true).unwrap();
        }
        // A source removal retires Camera first; it never reads as shed.
        store.retire(CAMERA, Some(at));
        assert!(store.shed_separate_files());
        assert_eq!(store.shed_frames(SCREEN), Some(1));
        assert_eq!(store.shed_frames(CAMERA), None);
        assert!(!store.shed_separate_files());
        // Only the file that shed is named.
        assert_eq!(store.claim_shed_report(), Some([None, Some(1), None]));

        // Nor is one that never took a frame: the take has no such file.
        let store = SourceIsoBatchStore::default();
        assert!(store.publish(store.membership(), 10, frames(10, at)));
        for role in [COMBINED, CAMERA] {
            store.select(0, role, |_| true).unwrap();
        }
        assert!(store.shed_separate_files());
        assert_eq!(store.claim_shed_report(), Some([None, None, Some(1)]));
    }

    #[test]
    fn combined_alone_still_reports_its_lag() {
        let store = SourceIsoBatchStore::default();
        let at = Instant::now();
        store.retire(SCREEN, None);
        store.retire(CAMERA, None);
        let mut alone = frames(10, at);
        alone[SCREEN] = None;
        alone[CAMERA] = None;
        assert!(store.publish(store.membership(), 10, alone));
        store.select(5, COMBINED, |_| true).unwrap();
        assert_eq!(
            store.select(2, COMBINED, |_| true).unwrap_err(),
            FELL_BEHIND
        );
        assert_eq!(store.claim_shed_report(), None);
    }

    #[test]
    fn a_shed_boundary_lands_on_its_frame_count() {
        let epoch = Instant::now();
        for fps in [24_u32, 30, 60] {
            for frames in [0_u64, 1, 29, 30, 1_234, 107_999] {
                let boundary = source_iso_frame_boundary(epoch, fps, frames);
                // The writer's terminal check: ceil(elapsed * fps).
                let covered = (boundary.duration_since(epoch).as_nanos() * u128::from(fps))
                    .div_ceil(1_000_000_000);
                assert_eq!(covered, u128::from(frames), "{frames} frames at {fps} fps");
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn source_iso_completed_batch_native_leases_hold_at_ring_cap_and_resume() {
        let Some(mut gpu) = crate::metal_compositor::MetalSceneCompositor::new() else {
            return;
        };
        let batches = SourceIsoBatchStore::default();
        batches.retire(SCREEN, None);
        batches.retire(CAMERA, None);
        let mut encoder_guards = Vec::new();
        let at = Instant::now();
        let mut freed_surface = None;
        for sequence in 1..=5 {
            let pixels = gpu
                .compose_bgra(8, 4, [sequence as f64 / 5.0, 0.0, 0.0, 1.0], &[])
                .unwrap();
            let target = gpu.latest_target_pixel_buffer().expect("native target");
            if sequence <= 2 {
                if sequence == 2 {
                    freed_surface = target.iosurface_id();
                }
                encoder_guards.push(target.begin_in_flight());
            } else {
                let mut frames = FrameStore::new(1);
                frames.publish_with_metadata(
                    sequence,
                    8,
                    4,
                    CompositorPixelFormat::yuv420p_with_metal_iosurface_target(8, 4),
                    CompositorFrameExportHandle::metal_target(target).with_presentation_time(at),
                    at,
                    pixels,
                );
                assert!(batches.publish(
                    batches.membership(),
                    sequence,
                    [frames.latest(), None, None]
                ));
                if sequence < 5 {
                    batches.select(sequence - 3, COMBINED, |_| true).unwrap();
                }
            }
        }
        // Two old VT targets plus two indexed batches and latest consume the
        // existing five slots. A sixth render must hold, never overwrite.
        assert!(gpu.compose_bgra(8, 4, [0.0, 1.0, 0.0, 1.0], &[]).is_none());
        assert!(gpu.target_ring_busy());
        let selected = batches.select(1, COMBINED, |_| true).unwrap().unwrap();
        assert_eq!(selected.frame.sequence, 4);
        assert_eq!(selected.frame.captured_at, at);
        encoder_guards.pop();
        assert!(gpu.compose_bgra(8, 4, [0.0, 1.0, 0.0, 1.0], &[]).is_some());
        assert_eq!(
            gpu.latest_target_pixel_buffer().unwrap().iosurface_id(),
            freed_surface
        );
        drop(selected);
        batches.retire(COMBINED, None);
        drop(encoder_guards);
        // All indexed, latest, selected and VT ownership has been released.
        for _ in 0..10 {
            assert!(gpu.compose_bgra(8, 4, [0.0, 0.0, 0.0, 1.0], &[]).is_some());
        }
    }
}

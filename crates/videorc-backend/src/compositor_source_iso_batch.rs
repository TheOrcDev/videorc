//! Bounded, leased snapshots for the local outputs of an ISO take: Combined,
//! the Screen file and one file per camera (plan 279 M7).
//! Compositor publication never waits for readers. Readers latch a completed
//! compositor tick by CFR index; a slow reader cannot pin unbounded history.
//!
//! Plan 200 D1: Combined is never the output that fails. When a member falls
//! too far behind, the separate files shed first, one at a time: the last
//! camera, then the one before it, then the Screen. Each ends at its own last
//! latched tick. One pause of an encoder is not that: the late member catches
//! up (W135).
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{CompositorFrameExportHandle, CompositorPixelFormat};
use crate::frame_store::FrameHandle;

type Handle = FrameHandle<CompositorPixelFormat, CompositorFrameExportHandle>;
pub(crate) const COMBINED: usize = 0;
pub(crate) const SCREEN: usize = 1;
/// The take's first camera; the others follow it.
pub(crate) const CAMERA: usize = 2;
/// Camera files in one take.
pub(crate) const MAX_CAMERA_FILES: usize = 4;
pub(crate) const MEMBERS: usize = CAMERA + MAX_CAMERA_FILES;
const INDEXED_BATCHES: u64 = 2;
/// W135: how far one member may trail the others before the separate files
/// shed. Two ticks once: a single pause of one encoder, 100 ms at 30 fps or
/// 50 ms at 60 fps, ended both files for the rest of the take. The same 250 ms
/// as the writers' own lag limit (`ISO_SHED_LAG`).
const LATE_LIMIT_MS: u64 = 250;
/// The encoders come up one after another, so a separate file may be this late
/// in the first `START_MS` of a take. Combined never gets more than
/// `LATE_LIMIT_MS`: beyond it a separate file makes way.
const START_LATE_LIMIT_MS: u64 = 1_000;
const START_MS: u64 = 2_000;
/// Stop gives a file 250 ms to encode what it still owes
/// (`ISO_TERMINAL_VIDEO_DRAIN`), and one that misses that fails and is not
/// published. A separate file later than half of that ends at its own last
/// tick instead: a clean, slightly shorter file.
const STOP_LATE_LIMIT_MS: u64 = 125;
/// Between two sheds: the encoder a file gave back needs a moment to show, and
/// every writer of the take sees the same lag at once.
const SHED_SPACING: Duration = Duration::from_millis(500);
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
    /// Left before the take started: the computer had no encoder for it.
    refused: [bool; MEMBERS],
    /// The member that fell too far behind when this file shed, and by how many
    /// ticks, for the log.
    shed_by: [Option<(usize, u64)>; MEMBERS],
    /// [`SourceIsoBatchStore::shed_late_files_at_stop`] has judged the files.
    judged_at_stop: bool,
    /// Turns the late limits into ticks. Zero: nobody may be late.
    fps: u64,
    last_shed_at: Option<Instant>,
    /// The newest tick Combined was given out of turn, while it was behind.
    combined_reached: u64,
    /// The indices recent gaps left out and no member had reached: from the
    /// first of them to the one the writer went on with (W198). In order, and
    /// none twice.
    gaps: VecDeque<(u64, u64)>,
}

impl BatchState {
    /// The file to give up next under pressure: the last camera, then the one
    /// before it, then the Screen. `None` when only Combined is left.
    fn next_to_shed(&self) -> Option<usize> {
        (SCREEN..MEMBERS)
            .rev()
            .find(|&role| self.membership.active[role])
    }

    /// Shed that file, unless one went less than [`SHED_SPACING`] ago.
    fn shed_next(
        &mut self,
        now: Instant,
        retired: &mut Vec<Arc<SourceIsoLeasedFrame>>,
    ) -> Option<usize> {
        let too_soon = self
            .last_shed_at
            .is_some_and(|at| now.saturating_duration_since(at) < SHED_SPACING);
        let file = self.next_to_shed().filter(|_| !too_soon)?;
        self.last_shed_at = Some(now);
        self.shed(file, retired);
        Some(file)
    }

    /// Plan 200 D1: end one separate file at its own last latched tick. Leases
    /// move into `retired` so the caller drops them outside the lock.
    fn shed(&mut self, role: usize, retired: &mut Vec<Arc<SourceIsoLeasedFrame>>) {
        self.shed_frames[role] = Some(self.last_index[role].map_or(0, |index| index + 1));
        self.take_out(role, retired);
        // The history goes on from the slowest pace that is left. A tick only
        // the shed file had read must not come back for the others, or their
        // picture would step backwards.
        self.highest_index = (0..MEMBERS)
            .filter(|&role| self.membership.active[role])
            .filter_map(|role| self.last_index[role])
            .max();
        let highest = self.highest_index;
        self.indexed.retain_mut(|(at, batch)| {
            let kept = Some(*at) <= highest;
            if !kept {
                retired.extend(batch.frames.iter_mut().filter_map(Option::take));
            }
            kept
        });
    }

    /// Membership is terminal for the take.
    fn take_out(&mut self, role: usize, retired: &mut Vec<Arc<SourceIsoLeasedFrame>>) {
        self.membership.active[role] = false;
        self.membership.generation += 1;
        let generation = self.membership.generation;
        let latest = self.latest.iter_mut();
        for batch in latest.chain(self.indexed.iter_mut().map(|(_, batch)| batch)) {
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

    /// How late a member is by its own doing. A writer that fell too far behind
    /// leaves a gap and is on time at once; the others were as late as it was a
    /// moment ago, and must not lose a file because it no longer is.
    fn late_by_itself(&self, index: u64) -> u64 {
        // A shed can take the history back to before a gap.
        let highest = self.highest_index.unwrap_or(0);
        let left_out: u64 = self
            .gaps
            .iter()
            .map(|&(from, to)| to.min(highest).saturating_sub(index.max(from)))
            .sum();
        self.late_by(index).saturating_sub(left_out)
    }

    /// Whether a member behind the history is close enough to catch up.
    fn may_catch_up(&self, index: u64, role: usize) -> bool {
        let starting = role != COMBINED && index * 1_000 < START_MS * self.fps;
        let limit_ms = if starting {
            START_LATE_LIMIT_MS
        } else {
            LATE_LIMIT_MS
        };
        self.late_by_itself(index) * 1_000 <= limit_ms * self.fps
    }

    /// What a late member takes: the oldest tick kept, a picture a little newer
    /// than the others had for that index, so no older one stays in memory for
    /// it. The oldest tick only moves forward, so the file's pictures never
    /// step back. `None`: read the newest completed tick instead, because
    /// Combined has shown a newer one already or a shed emptied the history.
    fn oldest_kept(&self, role: usize) -> Option<Arc<SourceIsoLeasedFrame>> {
        self.indexed
            .front()
            .and_then(|(_, batch)| batch.frames[role].clone())
            .filter(|frame| role != COMBINED || frame.frame.sequence >= self.combined_reached)
    }
}

#[derive(Debug)]
pub(crate) struct SourceIsoBatchStore {
    state: Mutex<BatchState>,
}

/// A screen and one camera.
impl Default for SourceIsoBatchStore {
    fn default() -> Self {
        Self::new(true, 1)
    }
}

impl SourceIsoBatchStore {
    /// Combined, the Screen file when the take has one, and a file for each of
    /// `cameras`.
    pub fn new(screen: bool, cameras: usize) -> Self {
        Self {
            state: Mutex::new(BatchState {
                membership: SourceIsoBatchMembership {
                    generation: 0,
                    active: std::array::from_fn(|role| match role {
                        COMBINED => true,
                        SCREEN => screen,
                        _ => role < CAMERA + cameras,
                    }),
                },
                latest: None,
                indexed: VecDeque::new(),
                highest_index: None,
                last_index: [None; MEMBERS],
                shed_frames: [None; MEMBERS],
                refused: [false; MEMBERS],
                shed_by: [None; MEMBERS],
                judged_at_stop: false,
                fps: 0,
                last_shed_at: None,
                combined_reached: 0,
                gaps: VecDeque::new(),
            }),
        }
    }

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
                let late = state.late_by(index);
                if !state.may_catch_up(index, role) {
                    // Plan 200 D1: a separate file this late ends here, alone.
                    // For Combined one file goes, and it reads the newest
                    // completed tick until it has caught up.
                    if role != COMBINED {
                        state.shed(role, &mut shed_leases);
                        state.shed_by[role] = Some((role, late));
                        return Err(LEFT_BATCH);
                    }
                    if state.next_to_shed().is_none() {
                        return Err(FELL_BEHIND);
                    }
                    if let Some(file) = state.shed_next(Instant::now(), &mut shed_leases) {
                        state.shed_by[file] = Some((COMBINED, late));
                    }
                } else if let Some(frame) = state.oldest_kept(role) {
                    state.last_index[role] =
                        Some(state.last_index[role].map_or(index, |at| at.max(index)));
                    return Ok(Some(frame));
                }
            }
            // W198: after a gap nobody has read the index before the newest
            // one. The newest completed tick may be past the one the others
            // fixed for that, and the next picture would step back.
            let latched = state.indexed.iter().any(|(at, _)| *at == index);
            let passed_over = !latched && state.highest_index.is_some_and(|at| index < at);
            if passed_over
                && !state.behind(index)
                && let Some(frame) = state.oldest_kept(role)
            {
                state.last_index[role] =
                    Some(state.last_index[role].map_or(index, |at| at.max(index)));
                return Ok(Some(frame));
            }
            let out_of_turn = passed_over || state.behind(index);
            let combined_reached = state.combined_reached;
            if let Some(selected) = state
                .indexed
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, batch)| batch.frames[role].clone())
                // Never back to a tick before one Combined has shown.
                .filter(|frame| {
                    role != COMBINED
                        || frame
                            .as_ref()
                            .is_none_or(|frame| frame.frame.sequence >= combined_reached)
                })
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
            if out_of_turn || latched {
                // The others keep the ticks they fixed for these indices.
                if role == COMBINED {
                    state.combined_reached = selected
                        .as_ref()
                        .map_or(combined_reached, |frame| frame.frame.sequence);
                }
                state.last_index[role] =
                    Some(state.last_index[role].map_or(index, |at| at.max(index)));
                return Ok(selected);
            }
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
    /// trigger). Shed one separate file so Combined keeps up; the next one goes
    /// only if the lag outlives [`SHED_SPACING`]. Answers the file it shed.
    pub fn shed_for_lag(&self, now: Instant) -> Option<usize> {
        let mut retired = Vec::new();
        let shed = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .shed_next(now, &mut retired);
        drop(retired);
        shed
    }

    /// W198: a writer left the indices from `from` up to `to` out and goes on
    /// at `to`. Only the ones ahead of every member count: a late writer that
    /// leaves out what another one has encoded excuses nobody.
    pub fn note_gap(&self, from: u64, to: u64) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let ahead = state.highest_index.map_or(0, |highest| highest + 1);
        let noted = state.gaps.back().map_or(0, |&(_, last)| last);
        let from = from.max(ahead).max(noted);
        if from < to {
            state.gaps.push_back((from, to));
        }
        // No member is further behind than a start allows.
        let oldest = to.saturating_sub(2 * START_LATE_LIMIT_MS * state.fps / 1_000);
        while state.gaps.front().is_some_and(|&(_, last)| last < oldest) {
            state.gaps.pop_front();
        }
    }

    /// W135: Stop reached a separate file that is still catching up, further
    /// behind than the Stop drain can encode. It ends at its own last latched
    /// tick; the other files are not touched. All files are judged at once and
    /// only once: every encoder and supervisor asks, and they act on the same
    /// answer.
    pub fn shed_late_files_at_stop(&self) {
        let mut retired = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if std::mem::replace(&mut state.judged_at_stop, true) {
                return;
            }
            for role in SCREEN..MEMBERS {
                let Some(last) = state.last_index[role].filter(|_| state.membership.active[role])
                else {
                    continue;
                };
                // Everything it owes, a gap of the others too: this is about
                // what the drain has time to encode.
                let late = state.late_by(last);
                if late * 1_000 > STOP_LATE_LIMIT_MS * state.fps {
                    state.shed_frames[role] = Some(last + 1);
                    state.shed_by[role] = Some((role, late));
                    state.take_out(role, &mut retired);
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

    /// Take out a file that has no encoder, before the take starts.
    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    pub fn refuse(&self, role: usize) {
        let mut retired = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.refused[role] = true;
            state.take_out(role, &mut retired);
        }
        drop(retired);
    }

    pub fn refused(&self, role: usize) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).refused[role]
    }

    /// Which member fell too far behind when this file shed, and by how many
    /// ticks. `None` when the writers' own lag limit shed it: that logs itself.
    pub fn shed_by(&self, role: usize) -> Option<(usize, u64)> {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).shed_by[role]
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
            state.take_out(role, &mut retired);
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
        // What a member that falls behind this history does is covered below;
        // here every member keeps up.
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
    /// The tick with only the members still recording in it.
    fn of_active(
        store: &SourceIsoBatchStore,
        sequence: u64,
        at: Instant,
    ) -> [Option<Handle>; MEMBERS] {
        let active = store.membership().active;
        let mut frames = frames(sequence, at);
        for role in 0..MEMBERS {
            frames[role] = frames[role].take().filter(|_| active[role]);
        }
        frames
    }

    fn separate_files(store: &SourceIsoBatchStore) -> Vec<usize> {
        let active = store.membership().active;
        (SCREEN..MEMBERS).filter(|&role| active[role]).collect()
    }

    /// Lets the next shed through without waiting for it.
    fn after_the_spacing(store: &SourceIsoBatchStore) {
        store.state.lock().unwrap().last_shed_at = None;
    }

    /// A take with a screen and two cameras.
    const ALL: [usize; 4] = [COMBINED, SCREEN, CAMERA, CAMERA + 1];

    /// Every member latches 0..=`from`, then all but `late` go on to `to`.
    fn one_member_pauses(fps: u32, late: usize, from: u64, to: u64) -> SourceIsoBatchStore {
        let store = SourceIsoBatchStore::new(true, 2);
        store.set_fps(fps);
        let at = Instant::now();
        for index in 0..=to {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            for role in ALL {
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
            for late in ALL {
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
                    assert_eq!(separate_files(&store), ALL[1..]);
                    // Nothing extra was kept for it.
                    assert!(store.state.lock().unwrap().indexed.len() <= 2);
                }
            }
        }
    }

    /// W198: every encoder was late together, and the first to reach the limit
    /// left its gap. The others are no later than before.
    #[test]
    fn a_gap_of_one_member_costs_the_others_no_file() {
        for first in ALL {
            let store = SourceIsoBatchStore::new(true, 2);
            store.set_fps(30);
            let at = Instant::now();
            for index in 0..=100 {
                assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
                for role in ALL {
                    store.select(index, role, |_| true).unwrap();
                }
            }
            // 500 ms late, the first goes on at 116; the others owe 101 to 115.
            store.note_gap(101, 116);
            assert!(store.publish(store.membership(), 130, frames(130, at)));
            store.select(116, first, |_| true).unwrap();
            for role in ALL.into_iter().filter(|&role| role != first) {
                for index in 101..=116 {
                    let frame = store
                        .select(index, role, |_| true)
                        .unwrap_or_else(|error| panic!("member {role}: {error}"));
                    assert_eq!(frame.expect("a picture").frame.sequence, 130);
                }
            }
            assert_eq!(separate_files(&store), ALL[1..]);
            // The gap excuses nobody afterwards: 8 ticks late is still too late.
            for index in 117..=125 {
                assert!(store.publish(store.membership(), index + 20, frames(index + 20, at)));
                store.select(index, first, |_| true).unwrap();
            }
            let late = ALL.into_iter().find(|&role| role != first).unwrap();
            let _ = store.select(117, late, |_| true);
            assert_eq!(separate_files(&store).len(), ALL.len() - 2);
        }
    }

    /// One writer goes on at 116 after a gap, another asks for 115, which
    /// nobody has read, when the compositor is already a picture further.
    #[test]
    fn the_index_before_a_gap_ends_never_shows_a_newer_picture_than_the_next() {
        for first in ALL {
            for second in ALL.into_iter().filter(|&role| role != first) {
                let store = one_member_pauses(30, second, 100, 100);
                let at = Instant::now();
                store.note_gap(101, 116);
                assert!(store.publish(store.membership(), 130, frames(130, at)));
                store.select(116, first, |_| true).unwrap();
                assert!(store.publish(store.membership(), 131, frames(131, at)));
                let shown = [115, 116, 117].map(|index| {
                    let frame = store.select(index, second, |_| true).unwrap();
                    frame.expect("a picture").frame.sequence
                });
                assert_eq!(shown, [130, 130, 131], "{second} after {first}");
                assert_eq!(separate_files(&store), ALL[1..]);
            }
        }
    }

    #[test]
    fn a_gap_excuses_only_the_ticks_no_member_had_reached() {
        let fps = 30;
        // Every member has read up to 100, then the gaps, then Combined reads
        // on at `reached`. How many ticks is a member at `index` excused?
        let excused = |gaps: &[(u64, u64)], reached: u64, index: u64| {
            let store = one_member_pauses(fps, SCREEN, 100, 100);
            for (from, to) in gaps {
                store.note_gap(*from, *to);
            }
            let at = Instant::now();
            assert!(store.publish(store.membership(), 300, frames(300, at)));
            store.select(reached, COMBINED, |_| true).unwrap();
            let state = store.state.lock().unwrap();
            state.late_by(index) - state.late_by_itself(index)
        };
        assert_eq!(excused(&[], 116, 101), 0);
        assert_eq!(
            excused(&[(101, 116)], 116, 95),
            15,
            "the whole gap is ahead"
        );
        assert_eq!(excused(&[(101, 116)], 116, 110), 6, "the rest of it");
        assert_eq!(excused(&[(101, 116)], 116, 116), 0, "past it");
        // A late writer leaves out what the others have: nobody is excused.
        assert_eq!(excused(&[(80, 96)], 101, 80), 0);
        assert_eq!(excused(&[(80, 101)], 101, 91), 0);
        // Only the part ahead of them counts, whichever gap comes first.
        assert_eq!(excused(&[(101, 116), (85, 115)], 116, 85), 15);
        assert_eq!(excused(&[(85, 115), (101, 116)], 116, 85), 15);
        // A second gap soon after adds to the first.
        assert_eq!(excused(&[(101, 114), (117, 120)], 120, 100), 16);
        // Not reached yet, as after a shed that took the history back.
        assert_eq!(excused(&[(101, 116)], 101, 95), 0);
    }

    /// Combined is on time and two files are not. The gap one of them takes
    /// must not keep the other.
    #[test]
    fn a_gap_of_a_late_file_does_not_excuse_another_late_file() {
        let store = one_member_pauses(30, SCREEN, 92, 100);
        store.note_gap(80, 100);
        assert!(store.select(93, SCREEN, |_| true).unwrap().is_some());
        let at = Instant::now();
        assert!(store.publish(store.membership(), 111, frames(111, at)));
        store.select(101, COMBINED, |_| true).unwrap();
        store.select(102, COMBINED, |_| true).unwrap();
        // 8 ticks late, past the limit.
        assert_eq!(store.select(94, SCREEN, |_| true).unwrap_err(), LEFT_BATCH);
        assert_eq!(separate_files(&store), ALL[2..]);
    }

    #[test]
    fn a_member_too_far_behind_still_costs_one_file() {
        let ends = |late: usize, from: u64, ticks: u64| {
            let store = one_member_pauses(30, late, from, from + 1 + ticks);
            let result = store.select(from + 1, late, |_| true);
            // A separate file goes itself; for Combined the last camera does.
            let file = if late == COMBINED { ALL[3] } else { late };
            let gone = !store.membership().active[file];
            assert_eq!(result.is_err(), late != COMBINED && gone);
            assert_eq!(store.shed_by(file), gone.then_some((late, ticks)));
            let others = ALL[1..].iter().filter(|&&role| role != file);
            assert!(others.into_iter().all(|&role| {
                store.membership().active[role] && store.shed_frames(role).is_none()
            }));
            gone
        };
        // Combined gets 250 ms, also at the start: it never waits for the others.
        assert!(!ends(COMBINED, 0, 7));
        assert!(ends(COMBINED, 0, 8));
        assert!(ends(COMBINED, 300, 8));
        // A separate file gets 1 s in the first 2 s of a take, 250 ms after.
        for role in ALL[1..].iter().copied() {
            assert!(!ends(role, 0, 30));
            assert!(ends(role, 0, 31));
            assert!(!ends(role, 58, 30));
            assert!(ends(role, 59, 30));
            assert!(!ends(role, 300, 7));
            assert!(ends(role, 300, 8));
        }
    }

    /// Combined shows the newest tick after a shed. Close enough to catch up
    /// again, it must not take the history's older one.
    #[test]
    fn a_combined_that_took_the_newest_tick_never_catches_up_backwards() {
        let store = one_member_pauses(30, COMBINED, 0, 9);
        let at = Instant::now();
        assert!(store.publish(store.membership(), 30, frames(30, at)));
        let mut reached = 0;
        for index in 1..=9 {
            let frame = store.select(index, COMBINED, |_| true).unwrap().unwrap();
            assert!(frame.frame.sequence >= reached, "a picture stepped back");
            reached = frame.frame.sequence;
        }
        assert_eq!(reached, 30);
        assert_eq!(
            separate_files(&store),
            [SCREEN, CAMERA],
            "one file made way"
        );
    }

    /// Two files may be late at once: a shed can empty the history the other
    /// one was catching up on.
    #[test]
    fn a_late_file_goes_on_when_a_shed_empties_the_history() {
        let store = SourceIsoBatchStore::new(true, 2);
        store.set_fps(30);
        let at = Instant::now();
        for index in 0..=8 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            store.select(index, CAMERA + 1, |_| true).unwrap();
            if index <= 6 {
                store.select(index, COMBINED, |_| true).unwrap();
            }
            if index == 0 {
                store.select(index, SCREEN, |_| true).unwrap();
                store.select(index, CAMERA, |_| true).unwrap();
            }
        }
        assert_eq!(store.shed_for_lag(at), Some(CAMERA + 1));
        assert!(store.state.lock().unwrap().indexed.is_empty());
        let frame = store.select(1, SCREEN, |_| true).unwrap().unwrap();
        assert_eq!(frame.frame.sequence, 18, "the newest completed tick");
        assert_eq!(separate_files(&store), [SCREEN, CAMERA]);
    }

    #[test]
    fn stop_ends_a_file_that_is_still_catching_up_at_its_own_last_tick() {
        for (fps, fits) in [(30, 3), (60, 7)] {
            for late in ALL[1..].iter().copied() {
                // Late, but the Stop drain has time for it: it ends with the take.
                let store = one_member_pauses(fps, late, 5, 5 + fits);
                store.shed_late_files_at_stop();
                assert_eq!(store.shed_frames(late), None);
                assert_eq!(separate_files(&store), ALL[1..]);

                // One tick more is too late, up to the whole second a start allows.
                for ticks in [fits + 1, u64::from(fps) - 1] {
                    let store = one_member_pauses(fps, late, 5, 5 + ticks);
                    store.shed_late_files_at_stop();
                    assert_eq!(store.shed_frames(late), Some(6), "what it encoded");
                    assert_eq!(store.shed_by(late), Some((late, ticks)));
                    let others = ALL[1..].iter().copied().filter(|&role| role != late);
                    let others: Vec<_> = others.collect();
                    assert_eq!(separate_files(&store), others, "the others are whole");
                    assert!(others.iter().all(|&role| store.shed_frames(role).is_none()));
                    assert_eq!(store.select(6, late, |_| true).unwrap_err(), LEFT_BATCH);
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
    fn a_lagging_combined_sheds_the_last_camera_first_and_one_at_a_time() {
        let store = SourceIsoBatchStore::new(true, 3);
        let at = Instant::now();
        let read = |index: u64| {
            for role in separate_files(&store) {
                store.select(index, role, |_| true).unwrap();
            }
        };
        for index in 0..4 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            if index == 0 {
                store.select(0, COMBINED, |_| true).unwrap();
            }
            read(index);
        }
        // Index 1 is past the two-tick history the separate files fixed.
        let mut reached = 0;
        let mut combined = |index: u64| {
            let frame = store
                .select(index, COMBINED, |_| true)
                .expect("Combined never fails while a separate file can go")
                .expect("a completed tick");
            assert!(frame.frame.sequence >= reached, "its picture stepped back");
            reached = frame.frame.sequence;
            reached
        };
        assert_eq!(combined(1), 13, "the newest completed tick");
        assert_eq!(separate_files(&store), [SCREEN, CAMERA, CAMERA + 1]);
        assert_eq!(store.shed_frames(CAMERA + 2), Some(4), "its last tick");
        assert_eq!(
            store.select(4, CAMERA + 2, |_| true).unwrap_err(),
            LEFT_BATCH
        );
        {
            let state = store.state.lock().unwrap();
            let kept = state
                .latest
                .iter()
                .chain(state.indexed.iter().map(|(_, b)| b));
            assert!(
                kept.into_iter()
                    .all(|batch| batch.frames[CAMERA + 2].is_none())
            );
        }

        // Still behind: the next one waits for the encoder to show relief.
        assert!(store.publish(store.membership(), 14, of_active(&store, 14, at)));
        read(4);
        assert_eq!(combined(2), 14);
        assert_eq!(separate_files(&store), [SCREEN, CAMERA, CAMERA + 1]);
        for left in [vec![SCREEN, CAMERA], vec![SCREEN], vec![]] {
            after_the_spacing(&store);
            combined(2);
            assert_eq!(separate_files(&store), left);
        }
        // Alone it goes on in its own time.
        assert!(store.publish(store.membership(), 15, of_active(&store, 15, at)));
        for index in 3..7 {
            assert_eq!(combined(index), 15);
        }
        assert_eq!(store.shed_frames(COMBINED), None);
        assert_eq!(store.shed_frames(SCREEN), Some(5));
        after_the_spacing(&store);
        assert_eq!(store.shed_for_lag(Instant::now()), None, "nothing left");
    }

    #[test]
    fn a_combined_that_catches_up_costs_one_file_and_never_steps_back() {
        let store = SourceIsoBatchStore::new(true, 2);
        let at = Instant::now();
        for index in 0..4 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            for role in [SCREEN, CAMERA, CAMERA + 1] {
                store.select(index, role, |_| true).unwrap();
            }
        }
        assert!(store.publish(store.membership(), 14, frames(14, at)));
        let combined = |index| {
            let frame = store.select(index, COMBINED, |_| true).unwrap().unwrap();
            frame.frame.sequence
        };
        // Indices 2 and 3 are in the history, at ticks 12 and 13, which are
        // older than the one Combined has just shown.
        assert_eq!([1, 2, 3].map(combined), [14, 14, 14]);
        assert_eq!(separate_files(&store), [SCREEN, CAMERA]);
        // From the next index on they share their ticks again.
        assert!(store.publish(store.membership(), 15, of_active(&store, 15, at)));
        let screen = store.select(4, SCREEN, |_| true).unwrap().unwrap();
        assert!(store.publish(store.membership(), 16, of_active(&store, 16, at)));
        assert_eq!((screen.frame.sequence, combined(4)), (15, 15));
    }

    #[test]
    fn a_separate_file_that_falls_behind_ends_alone() {
        let store = SourceIsoBatchStore::new(true, 2);
        let at = Instant::now();
        for index in 0..4 {
            assert!(store.publish(store.membership(), index + 10, frames(index + 10, at)));
            for role in [COMBINED, CAMERA, CAMERA + 1] {
                store.select(index, role, |_| true).unwrap();
            }
            if index == 0 {
                store.select(0, SCREEN, |_| true).unwrap();
            }
        }
        assert_eq!(store.select(1, SCREEN, |_| true).unwrap_err(), LEFT_BATCH);
        assert_eq!(store.shed_frames(SCREEN), Some(1));
        assert_eq!(separate_files(&store), [CAMERA, CAMERA + 1]);
        assert!(store.publish(store.membership(), 14, of_active(&store, 14, at)));
        for role in [COMBINED, CAMERA, CAMERA + 1] {
            let frame = store.select(4, role, |_| true).unwrap().unwrap();
            assert_eq!(frame.frame.sequence, 14);
        }
    }

    #[test]
    fn encoder_lag_sheds_one_file_and_waits_before_the_next() {
        let store = SourceIsoBatchStore::new(true, 3);
        let at = Instant::now();
        assert!(store.publish(store.membership(), 10, frames(10, at)));
        for role in 0..CAMERA + 3 {
            store.select(0, role, |_| true).unwrap();
        }
        // A camera whose source went retired first; it never reads as shed.
        store.retire(CAMERA + 1, Some(at));
        assert_eq!(store.shed_for_lag(at), Some(CAMERA + 2));
        // Every writer of the take sees the lag in the same moment.
        assert_eq!(store.shed_for_lag(at + Duration::from_millis(1)), None);
        assert_eq!(store.shed_for_lag(at + SHED_SPACING), Some(CAMERA));
        assert_eq!(store.shed_for_lag(at + SHED_SPACING * 2), Some(SCREEN));
        assert_eq!(store.shed_for_lag(at + SHED_SPACING * 3), None);
        assert_eq!(store.shed_frames(CAMERA + 1), None);
        assert_eq!(store.shed_frames(CAMERA), Some(1));
        // The writers' own lag limit logs itself.
        assert_eq!(store.shed_by(CAMERA), None);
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
                    std::array::from_fn(|role| frames.latest().filter(|_| role == COMBINED))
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

//! Plan 272, second half: the Preview's CPU ring gives the app no picture
//! that is pixel for pixel the one before.
//!
//! The compositor holds an unchanged picture only in a run nothing else reads
//! (`compositor_unchanged_tick.rs`). The Clips ring, on by default, a
//! recording and a stream each need every frame, so with any of them running
//! a still screen was written to the ring 30 times a second, and the app
//! rebuilt its whole window for each one.
//!
//! The ring's writer is where the Preview parts from the rest, so it compares
//! there: a picture equal to the last one written, drawn from the same scene
//! and with its sources as live, is not written. What is recorded, streamed or
//! kept for a clip never passes here. A changed pixel is written on the tick
//! that brings it, so Hide screen's edges, a cut and the first moving frame are
//! as quick as before.
//!
//! A picture is written again at least every [`UNCHANGED_REFRESH`], which keeps
//! the Preview's presenting watch fed, and the time held on purpose goes to the
//! compositor's own [`HeldTotal`], so Health takes it off the presenter's gap.
//!
//! Windows only, like the compositor's hold on this route: the ring is
//! unmeasured elsewhere. `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` turns it off.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::compositor::{HeldTotal, unchanged_hold_disabled};
use crate::preview_cpu_readback::ReadbackFrame;
use crate::preview_cpu_ring::CompositorFrame;

/// The longest the app goes without a picture. Under the compositor's own
/// heartbeat (1 s), so that each of those is written. When the compositor goes
/// quiet right after a picture that was held here, the writer writes that one
/// at this deadline ([`UnchangedPictures::rewrite_at`]), so the two never add
/// up to a gap the presenting watch would count twice.
const UNCHANGED_REFRESH: Duration = Duration::from_millis(900);

/// The most one held picture may account for: a longer wait for the next one
/// is a stall of whatever draws them.
const HELD_PICTURE_MAX: Duration = Duration::from_millis(100);

/// A picture as the writer got it, before it is converted for the ring. Kept
/// (one at a time) to compare the next one with.
#[derive(Clone)]
pub(crate) enum Picture {
    /// The CPU compositor's I420 bytes.
    Compositor(CompositorFrame),
    /// A Windows D3D11 session's Preview.
    Readback(Arc<ReadbackFrame>),
}

impl Picture {
    fn same_pixels(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Compositor(a), Self::Compositor(b)) => {
                (a.width, a.height) == (b.width, b.height) && a.bytes == b.bytes
            }
            (Self::Readback(a), Self::Readback(b)) => {
                (a.width, a.height, a.at_ring_size, a.source_live)
                    == (b.width, b.height, b.at_ring_size, b.source_live)
                    && a.bgra == b.bgra
            }
            _ => false,
        }
    }
}

struct Written {
    picture: Picture,
    ring_generation: u64,
    scene_revision: Option<u64>,
    at: Instant,
}

/// The writer's memory of the last picture it wrote.
#[derive(Default)]
pub(crate) struct UnchangedPictures {
    enabled: bool,
    last: Option<Written>,
    /// The last picture written or held, and the held total by then.
    last_seen: Option<(Instant, Duration)>,
    held_total: HeldTotal,
}

impl UnchangedPictures {
    /// The Preview's own ring. (A playback's ring uses the default: off.)
    pub(crate) fn for_preview(held_total: HeldTotal) -> Self {
        Self {
            enabled: cfg!(target_os = "windows") && !unchanged_hold_disabled(),
            held_total,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn enabled_for_test(held_total: HeldTotal) -> Self {
        Self {
            enabled: true,
            held_total,
            ..Self::default()
        }
    }

    /// Whether the app already has this picture, so it is not written.
    /// `scene_revision` is asked for only when the pixels are the same: a new
    /// scene that looks like the old one is still written, because the app
    /// waits for it, and so is a picture whose scene is not known.
    pub(crate) fn hold(
        &mut self,
        picture: &Picture,
        ring_generation: u64,
        scene_revision: impl FnOnce() -> Option<u64>,
        now: Instant,
    ) -> bool {
        let Some(last) = self.last.as_ref().filter(|_| self.enabled) else {
            return false;
        };
        let held = last.ring_generation == ring_generation
            && now.saturating_duration_since(last.at) < UNCHANGED_REFRESH
            && last.scene_revision.is_some()
            && last.picture.same_pixels(picture)
            && last.scene_revision == scene_revision();
        if held {
            self.count_as_held(now);
        }
        held
    }

    pub(crate) fn written(
        &mut self,
        picture: Picture,
        ring_generation: u64,
        scene_revision: Option<u64>,
        now: Instant,
    ) {
        if !self.enabled {
            return;
        }
        self.last = Some(Written {
            picture,
            ring_generation,
            scene_revision,
            at: now,
        });
        self.last_seen = Some((now, self.held_total.get()));
    }

    /// When the last picture written has to be followed by another, changed or
    /// not.
    pub(crate) fn rewrite_at(&self) -> Option<Instant> {
        self.last.as_ref().map(|last| last.at + UNCHANGED_REFRESH)
    }

    /// Until when the last picture seen is known to be what the program looks
    /// like: when it was seen, plus the time the compositor has held it on
    /// purpose since. A compositor that stalls adds nothing.
    pub(crate) fn known_current_until(&self, now: Instant) -> Option<Instant> {
        let (at, total) = self.last_seen?;
        Some(now.min(at + self.held_total.get().saturating_sub(total)))
    }

    /// What the app may take off its gap between two pictures, in all; `None`
    /// where nothing is held.
    pub(crate) fn held_total_ms(&self) -> Option<u32> {
        self.enabled
            .then(|| self.held_total.get().as_millis() as u32)
    }

    fn count_as_held(&mut self, now: Instant) {
        if let Some((at, total)) = self.last_seen {
            let held = now.saturating_duration_since(at).min(HELD_PICTURE_MAX);
            // Less what the compositor has counted for the same time.
            let counted = self.held_total.get().saturating_sub(total);
            self.held_total.add(held.saturating_sub(counted));
        }
        self.last_seen = Some((now, self.held_total.get()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::{CompositorFrameExportHandle, CompositorPixelFormat};
    use crate::frame_store::FrameStore;

    const FRAME: Duration = Duration::from_millis(33);
    const SCENE: Option<u64> = Some(5000);

    fn compositor(fill: u8) -> Picture {
        let mut store = FrameStore::new(2);
        store.publish_with_metadata(
            1,
            8,
            4,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            CompositorFrameExportHandle::default(),
            Instant::now(),
            vec![fill; 48],
        );
        Picture::Compositor(store.latest().unwrap())
    }

    fn readback(fill: u8, source_live: bool) -> Picture {
        Picture::Readback(Arc::new(ReadbackFrame {
            id: 1,
            sequence: 1,
            width: 4,
            height: 2,
            bgra: Arc::new(vec![fill; 32]),
            at_ring_size: true,
            scene_revision: SCENE,
            source_live,
            captured_at: Instant::now(),
        }))
    }

    fn after(picture: Picture, t0: Instant) -> UnchangedPictures {
        let mut unchanged = UnchangedPictures::enabled_for_test(HeldTotal::default());
        unchanged.written(picture, 1, SCENE, t0);
        unchanged
    }

    #[test]
    fn only_the_same_pixels_of_the_same_scene_and_ring_are_held() {
        let t0 = Instant::now();
        let t1 = t0 + FRAME;
        for picture in [compositor(7), readback(7, true)] {
            let mut unchanged = after(picture.clone(), t0);
            assert!(unchanged.hold(&picture, 1, || SCENE, t1));
            assert!(!unchanged.hold(&picture, 2, || SCENE, t1), "a new ring");
            assert!(
                !unchanged.hold(&picture, 1, || Some(5001), t1),
                "a new scene"
            );
            assert!(!unchanged.hold(&picture, 1, || None, t1), "scene not known");
        }
        let mut unchanged = after(compositor(7), t0);
        assert!(!unchanged.hold(&compositor(8), 1, || SCENE, t1));
        assert!(!unchanged.hold(&readback(7, true), 1, || SCENE, t1));
        let mut unchanged = after(readback(7, true), t0);
        assert!(!unchanged.hold(&readback(8, true), 1, || SCENE, t1));
        assert!(
            !unchanged.hold(&readback(7, false), 1, || SCENE, t1),
            "sources gone"
        );

        // The picture written last had no known scene: say this one's.
        let mut unchanged = UnchangedPictures::enabled_for_test(HeldTotal::default());
        unchanged.written(compositor(7), 1, None, t0);
        assert!(!unchanged.hold(&compositor(7), 1, || None, t1));
    }

    #[test]
    fn the_scene_is_asked_for_only_when_the_pixels_match() {
        let t0 = Instant::now();
        let mut unchanged = after(compositor(7), t0);
        assert!(!unchanged.hold(&compositor(8), 1, || unreachable!(), t0 + FRAME));
    }

    #[test]
    fn off_nothing_is_held_kept_or_counted() {
        let t0 = Instant::now();
        let mut unchanged = UnchangedPictures::default();
        unchanged.written(compositor(7), 1, SCENE, t0);
        assert!(unchanged.last.is_none());
        assert!(!unchanged.hold(&compositor(7), 1, || SCENE, t0 + FRAME));
        assert_eq!(unchanged.held_total_ms(), None);
    }

    /// Over ten seconds at 30 fps the app gets a picture often enough for the
    /// presenting watch (three checks 750 ms apart), and its gaps come out as
    /// one frame each once the held time is off them.
    #[test]
    fn a_still_picture_is_written_again_within_a_second_and_the_rest_is_counted() {
        let t0 = Instant::now();
        let mut unchanged = after(compositor(7), t0);
        let (mut written_at, mut total_ms, mut written) = (t0, 0, 0);
        for tick in 1..=300 {
            let now = t0 + FRAME * tick;
            if unchanged.hold(&compositor(7), 1, || SCENE, now) {
                continue;
            }
            let gap = now - written_at;
            assert!(gap <= Duration::from_secs(1), "{gap:?}");
            let held_ms = unchanged.held_total_ms().unwrap() - total_ms;
            assert_eq!(gap.as_millis() as u32 - held_ms, 33);
            total_ms += held_ms;
            written += 1;
            written_at = now;
            unchanged.written(compositor(7), 1, SCENE, now);
        }
        assert_eq!(written, 10);
    }

    #[test]
    fn only_the_compositors_own_hold_keeps_a_picture_current() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let total = HeldTotal::default();
        let mut unchanged = UnchangedPictures::enabled_for_test(total.clone());
        assert_eq!(unchanged.rewrite_at(), None);
        unchanged.written(compositor(7), 1, SCENE, t0);
        assert!(unchanged.hold(&compositor(7), 1, || SCENE, at(33)));
        assert_eq!(unchanged.rewrite_at(), Some(at(900)), "from the last write");
        assert_eq!(unchanged.known_current_until(at(900)), Some(at(33)));
        total.add(Duration::from_millis(800));
        assert_eq!(unchanged.known_current_until(at(900)), Some(at(833)));
        assert_eq!(unchanged.known_current_until(at(500)), Some(at(500)));
    }

    #[test]
    fn a_stall_and_the_compositors_own_hold_are_not_counted_again() {
        let t0 = Instant::now();
        // No picture for half a second: that is a stall.
        let mut unchanged = after(compositor(7), t0);
        assert!(unchanged.hold(&compositor(7), 1, || SCENE, t0 + Duration::from_millis(500)));
        assert_eq!(unchanged.held_total_ms(), Some(100));

        // The compositor held, and counted, 300 of these 333 ms.
        let total = HeldTotal::default();
        let mut unchanged = UnchangedPictures::enabled_for_test(total.clone());
        unchanged.written(compositor(7), 1, SCENE, t0);
        total.add(Duration::from_millis(300));
        assert!(unchanged.hold(&compositor(7), 1, || SCENE, t0 + Duration::from_millis(333)));
        assert_eq!(unchanged.held_total_ms(), Some(300));
    }
}

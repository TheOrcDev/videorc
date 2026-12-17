//! What a Windows screen capture does when the captured display changes size
//! under it (B9), as pure logic every platform tests.
//!
//! Windows Graphics Capture sizes its frame pool once. When the display grew
//! (1024x768 to 1280x800 in the Win11 VM), every frame still came in the old
//! 1024x768 buffer with a 1280x800 `ContentSize`, the CPU readback refused it
//! ("content 1280x800 exceeded texture 1024x768"), the source went to Failed
//! and nothing restarted it. The standard WGC answer is to recreate the pool
//! at the new content size from the frame callback and drop every frame
//! whose buffer is not its content's size: the frames after the recreate come
//! at the new size, so the Preview, the compositor (which fits each frame by
//! its own size) and a running take carry on with no Failed state and no cut.
//!
//! The decision reads the buffer the frame really sits in, not only the size
//! the pool was last recreated at: a frame captured into an old buffer before
//! the recreate can still be handed out after it, already reporting the new
//! content size.
//!
//! A direct D3D11 recording (the WGC texture straight into Media Foundation)
//! needs two more answers when its source texture changes size mid-take: new
//! encoder surfaces while the old ones finish encoding ([`RetiringSlots`]),
//! and where a source of a different shape lands on the fixed output
//! ([`fitted_source_rect`]).

// The Windows capture and encoder are the only callers; the logic is tested
// on every platform.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use crate::scene_geometry::{PixelRect, SignedPixelRect, contain_rect_pixels};

/// What the frame callback does with a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PoolFrame {
    /// The frame fills its buffer exactly: copy it and publish it.
    Use,
    /// The display changed size: recreate the pool at this size and drop
    /// this frame, whose buffer is still the old size (clipped when the
    /// display grew, padded when it shrank).
    RecreateAndSkip { width: i32, height: i32 },
    /// Drop the frame and keep the pool: no content (a zero size while the
    /// display mode switches), or an old buffer queued before a recreate
    /// that already asked for this content size.
    Skip,
}

/// `content` is the frame's `ContentSize`, `buffer` the size of the texture
/// it was captured into, and `pool` the size the pool was created or last
/// recreated at. Only a frame whose buffer is exactly its content is used,
/// so a published frame never claims more pixels than its texture holds
/// (B9's "content exceeded texture") nor carries padding.
pub(crate) fn pool_frame_action(
    content: (i32, i32),
    buffer: (i32, i32),
    pool: (i32, i32),
) -> PoolFrame {
    let (width, height) = content;
    if width <= 0 || height <= 0 {
        return PoolFrame::Skip;
    }
    if buffer == content {
        PoolFrame::Use
    } else if pool == content {
        // The recreate already happened; this buffer predates it.
        PoolFrame::Skip
    } else {
        PoolFrame::RecreateAndSkip { width, height }
    }
}

/// Where the source picture lands on a direct recording's fixed output: the
/// whole output when the shapes match (the direct path only starts with a
/// source of the output's shape), else the largest centred box of the
/// source's shape, so a display that changed shape mid-take is letterboxed
/// or pillarboxed, never stretched.
pub(crate) fn fitted_source_rect(
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
) -> PixelRect {
    let output = SignedPixelRect {
        x: 0,
        y: 0,
        width: output_width,
        height: output_height,
    };
    let fitted = contain_rect_pixels(f64::from(source_width), f64::from(source_height), output);
    let mut rect = PixelRect {
        x: u32::try_from(fitted.x).unwrap_or(0),
        y: u32::try_from(fitted.y).unwrap_or(0),
        width: fitted.width,
        height: fitted.height,
    };
    // A source a hair off the output's shape (1366x768 into 1920x1080 fits
    // as 1920x1079) would leave a 1 px black row: fill that axis instead.
    if output_width.saturating_sub(rect.width) <= FIT_SNAP_PX {
        rect.x = 0;
        rect.width = output_width;
    }
    if output_height.saturating_sub(rect.height) <= FIT_SNAP_PX {
        rect.y = 0;
        rect.height = output_height;
    }
    rect
}

/// A bar this thin or thinner is rounding, not a different shape.
const FIT_SNAP_PX: u32 = 1;

/// A fixed set of reusable slots (encoder surfaces) that can be swapped for a
/// new set while some old ones are still in flight. Slot indices are stable
/// for as long as a slot lives, because a submitted frame names its slot by
/// index until the encoder hands it back. An old slot that is free is
/// dropped at once; one still in flight is dropped when it is released, and
/// its index is reused by a later swap.
#[derive(Debug)]
pub(crate) struct RetiringSlots<T> {
    slots: Vec<Option<Slot<T>>>,
}

#[derive(Debug)]
struct Slot<T> {
    value: T,
    in_use: bool,
    retired: bool,
}

impl<T> RetiringSlots<T> {
    pub(crate) fn new(values: Vec<T>) -> Self {
        Self {
            slots: values
                .into_iter()
                .map(|value| {
                    Some(Slot {
                        value,
                        in_use: false,
                        retired: false,
                    })
                })
                .collect(),
        }
    }

    /// A current (not retired) slot nobody is using.
    pub(crate) fn free_slot(&self) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|slot| !slot.in_use && !slot.retired)
        })
    }

    pub(crate) fn has_free_slot(&self) -> bool {
        self.free_slot().is_some()
    }

    pub(crate) fn get(&self, index: usize) -> Option<&T> {
        self.slots
            .get(index)
            .and_then(Option::as_ref)
            .map(|slot| &slot.value)
    }

    pub(crate) fn mark_in_use(&mut self, index: usize) {
        if let Some(Some(slot)) = self.slots.get_mut(index) {
            slot.in_use = true;
        }
    }

    /// The encoder is done with this slot: free it, or drop it when it
    /// belongs to a set that was swapped out.
    pub(crate) fn release(&mut self, index: usize) {
        if let Some(entry) = self.slots.get_mut(index) {
            match entry {
                Some(slot) if slot.retired => *entry = None,
                Some(slot) => slot.in_use = false,
                None => {}
            }
        }
    }

    /// Swaps in a new set: old free slots are dropped now, old slots in
    /// flight keep their index until released, and the new slots fill the
    /// empty indices first.
    pub(crate) fn replace_all(&mut self, values: Vec<T>) {
        for entry in &mut self.slots {
            match entry {
                Some(slot) if slot.in_use => slot.retired = true,
                _ => *entry = None,
            }
        }
        let mut values = values.into_iter();
        for entry in &mut self.slots {
            if entry.is_none() {
                let Some(value) = values.next() else {
                    break;
                };
                *entry = Some(Slot {
                    value,
                    in_use: false,
                    retired: false,
                });
            }
        }
        self.slots.extend(values.map(|value| {
            Some(Slot {
                value,
                in_use: false,
                retired: false,
            })
        }));
        while self.slots.last().is_some_and(Option::is_none) {
            self.slots.pop();
        }
    }

    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.slots
            .iter()
            .flatten()
            .filter(|slot| slot.in_use)
            .count()
    }

    #[cfg(test)]
    pub(crate) fn live_slots(&self) -> usize {
        self.slots.iter().flatten().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grown_or_shrunk_display_recreates_the_pool_and_drops_the_old_frame() {
        // The Win11 VM shape: pool and buffers at 1024x768, the display grew.
        assert_eq!(
            pool_frame_action((1280, 800), (1024, 768), (1024, 768)),
            PoolFrame::RecreateAndSkip {
                width: 1280,
                height: 800
            }
        );
        // Shrinking recreates too: a padded buffer is not the picture.
        assert_eq!(
            pool_frame_action((800, 600), (1024, 768), (1024, 768)),
            PoolFrame::RecreateAndSkip {
                width: 800,
                height: 600
            }
        );
        // Only one dimension changed (a rotation to a same-width mode).
        assert_eq!(
            pool_frame_action((1024, 1280), (1024, 768), (1024, 768)),
            PoolFrame::RecreateAndSkip {
                width: 1024,
                height: 1280
            }
        );
        // A buffer of the new size publishes again.
        assert_eq!(
            pool_frame_action((1280, 800), (1280, 800), (1280, 800)),
            PoolFrame::Use
        );
        // A zero size mid mode switch is never a pool size.
        assert_eq!(
            pool_frame_action((0, 800), (1280, 800), (1280, 800)),
            PoolFrame::Skip
        );
        assert_eq!(
            pool_frame_action((1280, -1), (1280, 800), (1280, 800)),
            PoolFrame::Skip
        );
    }

    /// The pool as the frame callback drives it, under its lock: what it
    /// publishes and how many times it recreates.
    struct SimulatedPool {
        size: (i32, i32),
        recreates: usize,
    }

    impl SimulatedPool {
        fn frame(&mut self, content: (i32, i32), buffer: (i32, i32)) -> PoolFrame {
            let action = pool_frame_action(content, buffer, self.size);
            if let PoolFrame::RecreateAndSkip { width, height } = action {
                self.size = (width, height);
                self.recreates += 1;
            }
            action
        }
    }

    #[test]
    fn a_frame_queued_in_an_old_buffer_after_the_recreate_is_dropped_not_published() {
        let mut pool = SimulatedPool {
            size: (1024, 768),
            recreates: 0,
        };
        assert_eq!(pool.frame((1024, 768), (1024, 768)), PoolFrame::Use);
        // The display grows. Frame A recreates; frame B was already captured
        // into the other old buffer and arrives (or runs in a second callback
        // at once) after the recreate, reporting the new content size.
        assert_eq!(
            pool.frame((1280, 800), (1024, 768)),
            PoolFrame::RecreateAndSkip {
                width: 1280,
                height: 800
            }
        );
        assert_eq!(pool.frame((1280, 800), (1024, 768)), PoolFrame::Skip);
        // No second recreate for the same size.
        assert_eq!(pool.recreates, 1);
        // The first frame in a new buffer publishes.
        assert_eq!(pool.frame((1280, 800), (1280, 800)), PoolFrame::Use);

        // An old buffer reporting the OLD size after the recreate fills its
        // buffer exactly: a true picture, published as it is.
        assert_eq!(pool.frame((1024, 768), (1024, 768)), PoolFrame::Use);
        assert_eq!(pool.recreates, 1);

        // Grow again before the first recreate's frames arrive: one recreate
        // per size, and nothing published from a buffer of another size.
        assert_eq!(
            pool.frame((1920, 1080), (1280, 800)),
            PoolFrame::RecreateAndSkip {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(pool.frame((1920, 1080), (1280, 800)), PoolFrame::Skip);
        assert_eq!(pool.frame((1920, 1080), (1024, 768)), PoolFrame::Skip);
        assert_eq!(pool.frame((1920, 1080), (1920, 1080)), PoolFrame::Use);
        assert_eq!(pool.recreates, 2);
    }

    #[test]
    fn a_direct_recording_fits_a_reshaped_source_instead_of_stretching_it() {
        let full = PixelRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Same shape as the output: the whole output, as before.
        assert_eq!(fitted_source_rect(1280, 720, 1920, 1080), full);
        assert_eq!(fitted_source_rect(3840, 2160, 1920, 1080), full);
        // 16:10 into 16:9: pillarboxed and centred.
        assert_eq!(
            fitted_source_rect(1280, 800, 1920, 1080),
            PixelRect {
                x: 96,
                y: 0,
                width: 1728,
                height: 1080
            }
        );
        // A wider source is letterboxed.
        assert_eq!(
            fitted_source_rect(2560, 1080, 1920, 1080),
            PixelRect {
                x: 0,
                y: 135,
                width: 1920,
                height: 810
            }
        );
        // A degenerate source keeps the whole output.
        assert_eq!(fitted_source_rect(0, 0, 1920, 1080), full);
        // A near-16:9 display (1366x768 fits as 1920x1079) fills the output
        // instead of leaving a 1 px black row; the same in portrait.
        assert_eq!(fitted_source_rect(1366, 768, 1920, 1080), full);
        assert_eq!(
            fitted_source_rect(768, 1366, 1080, 1920),
            PixelRect {
                x: 0,
                y: 0,
                width: 1080,
                height: 1920
            }
        );
    }

    #[test]
    fn swapped_surfaces_keep_in_flight_slots_until_the_encoder_returns_them() {
        let mut slots = RetiringSlots::new(vec!["a0", "a1", "a2", "a3"]);
        assert_eq!(slots.free_slot(), Some(0));
        slots.mark_in_use(0);
        slots.mark_in_use(1);
        assert_eq!(slots.free_slot(), Some(2));
        assert_eq!(slots.in_flight(), 2);

        // The source resized with two surfaces still encoding.
        slots.replace_all(vec!["b0", "b1", "b2", "b3"]);
        // The two in flight keep their indices and their old surfaces.
        assert_eq!(slots.get(0), Some(&"a0"));
        assert_eq!(slots.get(1), Some(&"a1"));
        assert_eq!(slots.in_flight(), 2);
        // The freed old indices take new surfaces; the rest append.
        assert_eq!(slots.get(2), Some(&"b0"));
        assert_eq!(slots.get(3), Some(&"b1"));
        assert_eq!(slots.get(4), Some(&"b2"));
        assert_eq!(slots.get(5), Some(&"b3"));
        // A retired slot is never handed out, even before it is released.
        assert_eq!(slots.free_slot(), Some(2));

        // The encoder returns the old surfaces: they are dropped, not reused.
        slots.release(1);
        assert_eq!(slots.get(1), None);
        slots.release(0);
        assert_eq!(slots.get(0), None);
        assert_eq!(slots.in_flight(), 0);
        assert_eq!(slots.live_slots(), 4);
        assert_eq!(slots.free_slot(), Some(2));

        // A new surface in flight across a second resize, with holes to fill.
        slots.mark_in_use(2);
        slots.replace_all(vec!["c0", "c1", "c2", "c3"]);
        assert_eq!(slots.get(2), Some(&"b0"));
        assert_eq!(slots.get(0), Some(&"c0"));
        assert_eq!(slots.get(1), Some(&"c1"));
        assert_eq!(slots.get(3), Some(&"c2"));
        assert_eq!(slots.get(4), Some(&"c3"));
        assert_eq!(slots.get(5), None);
        // Never more than the in-flight surfaces plus one set.
        assert_eq!(slots.live_slots(), 5);
        slots.release(2);
        assert_eq!(slots.live_slots(), 4);

        // A double release or an unknown index changes nothing.
        slots.release(2);
        slots.release(99);
        assert_eq!(slots.live_slots(), 4);
    }

    #[test]
    fn a_resize_with_nothing_in_flight_is_a_plain_swap() {
        let mut slots = RetiringSlots::new(vec![1, 2, 3, 4]);
        slots.mark_in_use(3);
        slots.release(3);
        slots.replace_all(vec![5, 6, 7, 8]);
        assert_eq!(
            (0..4)
                .map(|index| slots.get(index).copied())
                .collect::<Vec<_>>(),
            vec![Some(5), Some(6), Some(7), Some(8)]
        );
        assert_eq!(slots.live_slots(), 4);
        assert!(slots.has_free_slot());
    }
}

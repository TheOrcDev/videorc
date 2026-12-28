//! Plan 279: the last guard before a camera's picture reaches an output.
//!
//! A camera with a background effect never shows its plain picture (plan 258
//! D2). The effect stage sees to that where frames are published. This is the
//! check behind it, for a path nobody thought of, and every picture handed to
//! the stream, the recording, a separate file, the Preview, a talk-show room or
//! a small picture passes it.
//!
//! - What the stage made, a processed frame or the cover, is marked on the
//!   frame itself, so one that waits in a delayed camera keeps its mark.
//! - What the app last said about the camera is one [`PlainPicture`] flag. The
//!   pool writes it, and every plain frame handed out carries it.
//!
//! A plain frame whose camera must not show one is replaced by the neutral
//! ground. The answer is always a frame: a separate file without one holds up
//! the whole recording.
//!
//! Only an effect the app has named hides a camera, and only where effects run.
//! One without a setting, or with Off, green or blue screen, always passes.
use std::time::{Duration, Instant};

use super::PreviewCameraPixelFormat;
use super::effect_stage::NEUTRAL_GROUND_BGRA;
use crate::frame_store::{CameraPicture, FrameHandle, FrameStore, PlainPicture};

type CameraFrame = FrameHandle<PreviewCameraPixelFormat>;

/// A ground this much older than the picture it stands in for is drawn anew:
/// an output takes a camera frame of a second ago for a stalled camera's.
const GROUND_RENEWED_AFTER: Duration = Duration::from_millis(500);
/// The effect takes a camera over within a frame or two. One the guard still
/// covers after this long is a fault, and the log says so.
const FAULT_AFTER: Duration = Duration::from_secs(2);

/// Whether nobody may see `frame`, as of now.
pub(super) fn must_hide(frame: &CameraFrame) -> bool {
    matches!(frame.camera_picture(), Some(CameraPicture::Plain(plain)) if plain.is_hidden())
}

fn neutral_ground(frame: &CameraFrame) -> CameraFrame {
    let pixels = frame.width as usize * frame.height as usize;
    let ground = FrameStore::new(0).publish_with_metadata(
        frame.sequence,
        frame.width,
        frame.height,
        PreviewCameraPixelFormat::Bgra8,
        (),
        frame.captured_at,
        NEUTRAL_GROUND_BGRA.repeat(pixels),
    );
    ground.mark_camera_picture(CameraPicture::Safe);
    ground
}

/// An output keeps the last frame it read, also of a camera that has stopped
/// since. An effect turned on meanwhile counts for that one too.
pub(crate) fn hide_if_plain(held: &mut CameraFrame) {
    if must_hide(held) {
        *held = neutral_ground(held);
    }
}

/// The guard of one camera session, beside its frame store.
#[derive(Debug, Default)]
pub(super) struct LastGuard {
    /// `None` only without a pool (tests): every frame passes.
    plain: Option<PlainPicture>,
    camera_id: String,
    ground: Option<CameraFrame>,
    covering: Option<Covering>,
}

/// Plain frames replaced without a break.
#[derive(Debug)]
struct Covering {
    since: Instant,
    told: bool,
}

impl LastGuard {
    pub(super) fn camera_id(&self) -> &str {
        &self.camera_id
    }

    pub(super) fn watch(&mut self, camera_id: &str, plain: PlainPicture) {
        self.camera_id = camera_id.to_string();
        self.plain = Some(plain);
    }

    /// `frame`, or the neutral ground when nobody may see it.
    pub(super) fn pass(&mut self, frame: CameraFrame) -> CameraFrame {
        let Some(plain) = self.plain.as_ref() else {
            return frame;
        };
        if frame.camera_picture().is_none() {
            frame.mark_camera_picture(CameraPicture::Plain(plain.clone()));
        }
        if !must_hide(&frame) {
            self.ground = None;
            if self.covering.take().is_some_and(|covering| covering.told) {
                tracing::info!("Camera {} is no longer covered.", self.camera_id);
            }
            return frame;
        }
        let at = frame.captured_at;
        let covering = self.covering.get_or_insert(Covering {
            since: at,
            told: false,
        });
        let covered_for = at.saturating_duration_since(covering.since);
        if !covering.told && covered_for >= FAULT_AFTER {
            covering.told = true;
            tracing::warn!(
                "Camera {} has been covered for {} ms: the app named a background effect for it, and its frames come without one.",
                self.camera_id,
                covered_for.as_millis()
            );
        }
        let current = self.ground.take().filter(|ground| {
            (ground.width, ground.height) == (frame.width, frame.height)
                && frame
                    .captured_at
                    .saturating_duration_since(ground.captured_at)
                    < GROUND_RENEWED_AFTER
        });
        self.ground
            .insert(current.unwrap_or_else(|| neutral_ground(&frame)))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn publish(store: &mut FrameStore<PreviewCameraPixelFormat>, sequence: u64) -> CameraFrame {
        let room = vec![200; 8 * 4 * 4];
        let format = PreviewCameraPixelFormat::Bgra8;
        store.publish(sequence, 8, 4, format, Instant::now(), room)
    }

    fn is_ground(frame: &CameraFrame) -> bool {
        let (pixels, rest) = frame.bytes.as_chunks::<4>();
        rest.is_empty()
            && pixels.len() == 32
            && pixels.iter().all(|pixel| *pixel == NEUTRAL_GROUND_BGRA)
    }

    #[test]
    fn a_plain_frame_of_a_camera_with_an_effect_is_never_handed_out() {
        let plain = PlainPicture::default();
        let mut store = FrameStore::new(1);
        let mut guard = LastGuard::default();
        guard.watch("camera", plain.clone());

        let first = publish(&mut store, 1);
        let mut held = guard.pass(first.clone());
        assert!(FrameHandle::ptr_eq(&held, &first), "Off: the plain picture");

        plain.set_hidden(true);
        // The one already handed out, and the next: always a frame.
        hide_if_plain(&mut held);
        assert!(is_ground(&held));
        let shown = guard.pass(publish(&mut store, 2));
        assert!(is_ground(&shown));
        assert_eq!((shown.width, shown.height, shown.sequence), (8, 4, 2));
        // Not drawn again for every frame.
        let again = guard.pass(publish(&mut store, 3));
        assert!(FrameHandle::ptr_eq(&again, &shown));

        // What the stage made passes, however long it waited.
        let processed = publish(&mut store, 4);
        processed.mark_camera_picture(CameraPicture::Safe);
        publish(&mut store, 5);
        assert!(FrameHandle::ptr_eq(
            &guard.pass(processed.clone()),
            &processed
        ));

        plain.set_hidden(false);
        let last = publish(&mut store, 6);
        assert!(FrameHandle::ptr_eq(&guard.pass(last.clone()), &last));
    }

    #[test]
    fn the_ground_is_renewed_before_an_output_calls_the_camera_stalled() {
        let plain = PlainPicture::default();
        plain.set_hidden(true);
        let mut store: FrameStore<PreviewCameraPixelFormat> = FrameStore::new(1);
        let mut guard = LastGuard::default();
        guard.watch("camera", plain);
        let start = Instant::now();
        for step in 0..90_u64 {
            let at = start + Duration::from_millis(step * 33);
            let format = PreviewCameraPixelFormat::Bgra8;
            let frame = store.publish(step, 8, 4, format, at, vec![200; 8 * 4 * 4]);
            let shown = guard.pass(frame);
            assert!(is_ground(&shown));
            assert!(at - shown.captured_at < GROUND_RENEWED_AFTER, "step {step}");
            // The log names it once, after two seconds.
            let told = guard.covering.as_ref().unwrap().told;
            assert_eq!(told, at - start >= FAULT_AFTER, "step {step}");
        }
    }

    /// What the guard costs for a frame that passes. Run by hand:
    /// `cargo test --release -p videorc-backend guard_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn guard_cost() {
        const ROUNDS: u32 = 1_000_000;
        let mut store = FrameStore::new(1);
        let frame = publish(&mut store, 1);
        let mut guard = LastGuard::default();
        guard.watch("camera", PlainPicture::default());
        let began = Instant::now();
        for _ in 0..ROUNDS {
            std::hint::black_box(guard.pass(std::hint::black_box(frame.clone())));
        }
        println!("{:?} a frame", began.elapsed() / ROUNDS);
    }
}

//! Plan 279 M11: a close-up, a closer framing of a camera that is open anyway.
//!
//! It narrows the main camera box's crop once per tick, after the separate
//! source recordings took their full pictures, on the program and the vertical
//! scene alike (`compositor::main_camera_close_up`). The scene itself keeps the
//! box's own crop, so a cut back needs no memory and the editor's boxes never
//! move. Nothing here opens a camera.
use videorc_protocol::cameras::CameraCloseUp;

use crate::focus_zoom::{SourcePoint, VisibleArea, zoomed_transform};
use crate::protocol::SceneTransform;

const MIN_ZOOM: f64 = 1.25;
const MAX_ZOOM: f64 = 2.0;
/// With the Lens: closer than this, a camera has no detail left.
const MAX_TOTAL_ZOOM: f64 = 3.0;

/// The box's crop, narrowed to the close-up of `shown`: the part of the crop
/// the box has room for, which in a portrait or a square box is a slice of it.
/// `from_the_right`: the camera is mirrored, so the crop's left is what viewers
/// see on the right.
pub fn close_up_transform(
    transform: &SceneTransform,
    shown: VisibleArea,
    close_up: &CameraCloseUp,
    from_the_right: bool,
) -> SceneTransform {
    let crop = VisibleArea::of(transform);
    // The longer side of the crop: a slice is no zoom of the camera.
    let lens = 1.0 / crop.width.max(crop.height);
    let zoom = (f64::from(close_up.zoom_pct) / 100.0)
        .clamp(MIN_ZOOM, MAX_ZOOM)
        .min(MAX_TOTAL_ZOOM / lens);
    // The offset is a share of the room the closer view has to move in.
    let centre = |start: f64, span: f64, offset: i32| {
        let room = span - span / zoom;
        start + span / 2.0 + room / 2.0 * f64::from(offset.clamp(-100, 100)) / 100.0
    };
    let offset_x = if from_the_right {
        -close_up.offset_x
    } else {
        close_up.offset_x
    };
    let centre = SourcePoint {
        x: centre(shown.left, shown.width, offset_x),
        y: centre(shown.top, shown.height, close_up.offset_y),
    };
    let box_as_shown = SceneTransform {
        crop_left: shown.left,
        crop_top: shown.top,
        crop_right: (1.0 - shown.left - shown.width).max(0.0),
        crop_bottom: (1.0 - shown.top - shown.height).max(0.0),
        ..transform.clone()
    };
    zoomed_transform(&box_as_shown, centre, zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(crop: [f64; 4]) -> SceneTransform {
        SceneTransform {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.4,
            crop_left: crop[0],
            crop_top: crop[1],
            crop_right: crop[2],
            crop_bottom: crop[3],
        }
    }

    /// [`close_up_transform`] in a box with room for its whole crop.
    fn close_up_transform(
        transform: &SceneTransform,
        close_up: &CameraCloseUp,
        from_the_right: bool,
    ) -> SceneTransform {
        super::close_up_transform(
            transform,
            VisibleArea::of(transform),
            close_up,
            from_the_right,
        )
    }

    fn at(zoom_pct: u32, offset_x: i32, offset_y: i32) -> CameraCloseUp {
        CameraCloseUp {
            zoom_pct,
            offset_x,
            offset_y,
        }
    }

    fn near(one: f64, other: f64) -> bool {
        (one - other).abs() < 1e-9
    }

    #[test]
    fn it_only_narrows_what_the_box_shows_and_keeps_its_shape() {
        // The whole camera, a Lens zoom, a cut edge, the middle 9:16 slice.
        for crop in [
            [0.0; 4],
            [0.2, 0.1, 0.13, 0.23],
            [0.3, 0.0, 0.0, 0.0],
            [0.342, 0.0, 0.342, 0.0],
        ] {
            let wide = framed(crop);
            let area = VisibleArea::of(&wide);
            for zoom in [100, 125, 160, 200, 900] {
                for x in [-300, -100, -20, 0, 55, 100] {
                    for y in [-100, 0, 100] {
                        for mirrored in [false, true] {
                            let close = close_up_transform(&wide, &at(zoom, x, y), mirrored);
                            let view = VisibleArea::of(&close);
                            assert!(view.width < area.width && view.height < area.height);
                            assert!(near(view.width / area.width, view.height / area.height));
                            assert!(view.width >= area.width / 2.0 - 1e-9);
                            for (inner, outer) in [
                                (close.crop_left, wide.crop_left),
                                (close.crop_top, wide.crop_top),
                                (close.crop_right, wide.crop_right),
                                (close.crop_bottom, wide.crop_bottom),
                            ] {
                                assert!(inner >= outer - 1e-9, "{crop:?} {zoom} {x} {y}");
                            }
                            // The box stays where it is.
                            assert_eq!(
                                (close.x, close.y, close.width, close.height),
                                (wide.x, wide.y, wide.width, wide.height)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn its_offset_is_the_side_viewers_see() {
        let wide = framed([0.0; 4]);
        let left = close_up_transform(&wide, &at(200, -100, -100), false);
        assert!(near(left.crop_left, 0.0) && near(left.crop_right, 0.5));
        assert!(near(left.crop_top, 0.0) && near(left.crop_bottom, 0.5));
        // Drawn mirrored, the picture's left is the camera's right; up stays up.
        let mirrored = close_up_transform(&wide, &at(200, -100, -100), true);
        assert!(near(mirrored.crop_left, 0.5) && near(mirrored.crop_right, 0.0));
        assert!(near(mirrored.crop_top, 0.0));
        let middle = close_up_transform(&wide, &at(200, 0, 0), true);
        assert!(near(middle.crop_left, 0.25) && near(middle.crop_right, 0.25));
    }

    #[test]
    fn with_the_lens_it_stops_at_three_times() {
        // The Lens at 2: the box shows half of the camera already.
        let lens = framed([0.25; 4]);
        let close = close_up_transform(&lens, &at(200, 0, 0), false);
        assert!(near(VisibleArea::of(&close).width, 1.0 / 3.0));
        // A portrait slice is no zoom: its height is still whole.
        let slice = framed([0.342, 0.0, 0.342, 0.0]);
        let close = close_up_transform(&slice, &at(200, 0, 0), false);
        assert!(near(VisibleArea::of(&close).height, 0.5));
    }
}
